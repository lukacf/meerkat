/**
 * The facts of an input (`inputFacts`) and the urgent notice of a keyed send
 * (`send(identity, content, { idempotencyKey, notice: "urgent" })`). A keyed
 * send marked urgent is the operator's urgent notice: the member's next turn
 * takes it first and names it. `inputFacts` reads, for an input named as
 * `sendStatus` names it, whether the input is such a notice and whether a
 * turn showed it, and whether the member acknowledged it. A gateway that
 * predates the notice would ignore the field and send ordinary work, so the
 * SDK refuses a notice, typed, unless the gateway advertises
 * `meta/input_facts`, the read that ships with it.
 */
import { describe, it } from "node:test";
import assert from "node:assert/strict";

import { CapabilityUnavailableError } from "../src/errors.js";
import { parseInputFact, parseInputFactsResult } from "../src/types.js";
import { runtimeConfig } from "./runtime-config.js";

const RECEIPT = {
  delivery_id: "delivery-1",
  committed_at_ms: 1_761_000_000_000,
  status: { state: "admitted", session_id: "session-1", input_id: "input-1" },
};
const TOLD_AT = "2026-12-01T09:00:00Z";
const ACKNOWLEDGED_AT = "2026-12-01T09:00:05Z";

const FACTS: Readonly<Record<string, unknown>> = {
  told: {
    notice: { state: "told", at: TOLD_AT },
    acknowledged: { state: "not_acknowledged" },
  },
  acknowledged: {
    notice: { state: "told", at: TOLD_AT },
    acknowledged: { state: "acknowledged", at: ACKNOWLEDGED_AT },
  },
  ordinary: {
    notice: { state: "none" },
    acknowledged: { state: "not_acknowledged" },
  },
  withheld: {
    notice: { state: "not_known" },
    acknowledged: { state: "not_known" },
  },
  // What a later gateway may answer: a state and members this SDK does not
  // know, and a fact it does not carry.
  later: {
    notice: { state: "expired", at: TOLD_AT, by: "operator" },
    seen_by: ["desk"],
  },
};

async function makeRuntime(notices: boolean, steer = false) {
  const { MetaRuntime } = await import("../src/runtime.js");
  const calls: { method: string; params: Record<string, unknown> }[] = [];
  const rt = new MetaRuntime(runtimeConfig());
  (rt as unknown as Record<string, unknown>)._rpc = async (
    method: string,
    params: Record<string, unknown> = {},
  ) => {
    calls.push({ method, params });
    switch (method) {
      case "meta/capabilities":
        return {
          contract_version: "0.6.0",
          methods: notices
            ? ["meta/send", "meta/status_identity", "meta/send_status", "meta/input_facts"]
            : ["meta/send", "meta/status_identity", "meta/send_status"],
          feature_capabilities: steer ? ["keyed_send_handling_mode"] : [],
          loaded_modules: [],
        };
      case "meta/send":
        return "idempotency_key" in params ? { continuation: RECEIPT } : { fencing_token: 1 };
      case "meta/input_facts":
        return { facts: FACTS[String(params.input_id)] ?? null };
      default:
        return {};
    }
  };
  const sent = (method: string) =>
    calls.filter((call) => call.method === method).map((call) => call.params);
  return { rt, calls, sent };
}

describe("input facts", () => {
  it("reads a notice told, then acknowledged", async () => {
    const { rt, sent } = await makeRuntime(true);
    const told = await rt.inputFacts("librarian", "session-1", "told");
    const acknowledged = await rt.inputFacts("librarian", "session-1", "acknowledged");
    assert.equal(told.facts?.notice.state, "told");
    assert.equal(told.facts?.notice.at, TOLD_AT);
    assert.equal(told.facts?.acknowledged.state, "not_acknowledged");
    assert.equal(told.facts?.acknowledged.at, null);
    assert.equal(acknowledged.facts?.acknowledged.state, "acknowledged");
    assert.equal(acknowledged.facts?.acknowledged.at, ACKNOWLEDGED_AT);
    assert.deepEqual(sent("meta/input_facts"), [
      { identity: "librarian", session_id: "session-1", input_id: "told" },
      { identity: "librarian", session_id: "session-1", input_id: "acknowledged" },
    ]);
  });

  it("reads ordinary work, a withheld copy and an unknown input", async () => {
    const { rt } = await makeRuntime(true);
    const ordinary = await rt.inputFacts("librarian", "session-1", "ordinary");
    const withheld = await rt.inputFacts("librarian", "session-1", "withheld");
    const unknown = await rt.inputFacts("librarian", "session-1", "no-such-input");
    assert.equal(ordinary.facts?.notice.state, "none");
    assert.equal(ordinary.facts?.acknowledged.state, "not_acknowledged");
    assert.equal(withheld.facts?.notice.state, "not_known");
    assert.equal(withheld.facts?.acknowledged.state, "not_known");
    assert.equal(unknown.facts, null, "the session holds no such input");
  });

  it("keeps a state it does not know and never fails on an added member", async () => {
    const { rt } = await makeRuntime(true);
    const later = await rt.inputFacts("librarian", "session-1", "later");
    assert.equal(later.facts?.notice.state, "expired", "kept as sent");
    assert.deepEqual(later.facts?.notice.raw, { state: "expired", at: TOLD_AT, by: "operator" });
    assert.deepEqual(
      later.facts?.acknowledged,
      { state: "not_known", at: null, raw: {} },
      "a fact the answer does not carry is not known",
    );
    assert.deepEqual(later.facts?.raw.seen_by, ["desk"]);
  });

  it("reads malformed wire values as not known", () => {
    assert.deepEqual(parseInputFact(null), { state: "not_known", at: null, raw: {} });
    assert.equal(parseInputFact({ state: 7 }).state, "not_known");
    assert.equal(parseInputFact({ state: "told", at: 12 }).at, null);
    assert.equal(parseInputFactsResult({}).facts, null);
    assert.equal(parseInputFactsResult({ facts: null }).facts, null);
  });
});

describe("urgent notice on a keyed send", () => {
  it("forwards the notice with the key", async () => {
    const { rt, sent } = await makeRuntime(true);
    const result = await rt.send("librarian", "Stop the rollout.", {
      idempotencyKey: "urgent-1",
      notice: "urgent",
    });
    assert.equal(result.deliveryId, "delivery-1");
    assert.deepEqual(sent("meta/send"), [
      {
        identity: "librarian",
        content: "Stop the rollout.",
        idempotency_key: "urgent-1",
        notice: "urgent",
      },
    ]);
  });

  it("sends a keyed send without a notice as before", async () => {
    const { rt, sent } = await makeRuntime(false);
    await rt.send("librarian", "Ingest item 1.", { idempotencyKey: "item-1" });
    assert.deepEqual(
      sent("meta/send"),
      [{ identity: "librarian", content: "Ingest item 1.", idempotency_key: "item-1" }],
      "no notice field is sent, and the notice's capability is not asked for",
    );
  });

  it("refuses a notice, typed, on a gateway that does not serve notices", async () => {
    const { rt, sent } = await makeRuntime(false);
    await assert.rejects(
      rt.send("librarian", "Stop the rollout.", { idempotencyKey: "urgent-2", notice: "urgent" }),
      (error: unknown) =>
        error instanceof CapabilityUnavailableError &&
        error.method === "meta/send" &&
        (error.data as Record<string, unknown>).requires === "meta/input_facts",
    );
    assert.deepEqual(sent("meta/send"), [], "nothing is sent as ordinary work");
  });

  it("refuses a notice without a key, or with a steer, before any call", async () => {
    const { rt, calls } = await makeRuntime(true, true);
    await assert.rejects(
      rt.send("librarian", "Stop the rollout.", { notice: "urgent" } as unknown as {
        idempotencyKey: string;
      }),
      /idempotencyKey/,
    );
    await assert.rejects(
      rt.send("librarian", "Stop the rollout.", {
        idempotencyKey: "urgent-3",
        handlingMode: "steer",
        notice: "urgent",
      }),
      /steer/,
    );
    assert.deepEqual(calls, []);
  });
});
