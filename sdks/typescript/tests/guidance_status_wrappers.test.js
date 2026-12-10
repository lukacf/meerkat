/**
 * Product guidance on the TypeScript SDK.
 *
 * `session/guidance_status` reads where a session stands with each guidance
 * the product gives it. The read sends the exact RPC literal with snake_case
 * params and keeps the wire shape. Its vocabularies may grow: a status, a
 * road or a reason this SDK does not know reads as `{ unknown: <the value> }`
 * and never fails the read, and is never read as a value the SDK knows.
 */
import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { MeerkatClient, MeerkatError, Session } from "../dist/index.js";

const SESSION_ID = "019a2b3c-0000-7000-8000-000000000001";
const DIGEST = `sha256:${"a".repeat(64)}`;

function record(fields) {
  return { guidance: "work-orders", version: 1, content_sha256: DIGEST, ...fields };
}

function statusOf(...records) {
  return { session_id: SESSION_ID, guidance: records };
}

function fakeClient(results) {
  const client = new MeerkatClient();
  const calls = [];
  client.request = async (method, params) => {
    calls.push({ method, params });
    const result = results[method];
    if (!result) {
      throw new Error(`no canned result for ${method}`);
    }
    return structuredClone(result);
  };
  return { client, calls };
}

describe("guidance status wrappers", () => {
  it("exposes the guidance read", () => {
    assert.equal(typeof MeerkatClient.prototype.sessionGuidanceStatus, "function");
    assert.equal(typeof Session.prototype.guidanceStatus, "function");
  });

  it("sends the exact request and keeps every known form", async () => {
    const wire = statusOf(
      record({ status: "given", road: "birth" }),
      record({ guidance: "b", status: "given", road: "run_start" }),
      record({ guidance: "c", status: "deferred", reason: "awaiting_run_start" }),
      record({ guidance: "d", status: "deferred", reason: "folded" }),
      record({ guidance: "d2", status: "deferred", reason: "awaiting_first_run" }),
      record({ guidance: "e", status: "unavailable", reason: "governed_host" }),
      record({ guidance: "f", status: "unavailable", reason: "skills_unavailable" }),
      record({ guidance: "g", status: "unavailable", reason: "unresolved" }),
      record({ guidance: "h", status: "not_applicable" }),
    );
    const { client, calls } = fakeClient({ "session/guidance_status": wire });
    const session = new Session(client, { sessionId: SESSION_ID, sessionRef: undefined });

    const status = await session.guidanceStatus();

    assert.deepEqual(calls, [
      { method: "session/guidance_status", params: { session_id: SESSION_ID } },
    ]);
    assert.deepEqual(status, wire);
  });

  it("a session no guidance was matched to reads an empty list", async () => {
    const { client } = fakeClient({ "session/guidance_status": statusOf() });
    assert.deepEqual(await client.sessionGuidanceStatus(SESSION_ID), {
      session_id: SESSION_ID,
      guidance: [],
    });
  });

  it("unknown statuses, roads and reasons read as the unknown form", async () => {
    const { client } = fakeClient({
      "session/guidance_status": statusOf(
        record({ status: "postponed", reason: "awaiting_the_tide" }),
        record({ guidance: "b", status: "given", road: "carrier_pigeon" }),
      ),
    });

    const status = await client.sessionGuidanceStatus(SESSION_ID);

    assert.deepEqual(status.guidance[0].status, { unknown: "postponed" });
    assert.deepEqual(status.guidance[0].reason, { unknown: "awaiting_the_tide" });
    assert.equal("road" in status.guidance[0], false);
    assert.equal(status.guidance[1].status, "given");
    assert.deepEqual(status.guidance[1].road, { unknown: "carrier_pigeon" });
  });

  it("a malformed result fails the read", async () => {
    for (const broken of [
      { session_id: SESSION_ID },
      { session_id: SESSION_ID, guidance: {} },
      statusOf({ guidance: "work-orders", version: 1, status: "given" }),
      statusOf(record({ status: 7 })),
      statusOf(record({ status: "given", version: -1 })),
      statusOf(record({ status: "given", version: 1.5 })),
      { guidance: [] },
    ]) {
      const { client } = fakeClient({ "session/guidance_status": broken });
      await assert.rejects(client.sessionGuidanceStatus(SESSION_ID), (error) => {
        assert.ok(error instanceof MeerkatError);
        assert.equal(error.code, "INVALID_RESPONSE");
        return true;
      });
    }
  });
});
