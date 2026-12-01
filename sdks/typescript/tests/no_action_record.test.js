/**
 * The no-action record read (`session/no_action_record`): the wrappers send
 * the exact RPC literal, give the run id only when the caller names a run,
 * and answer the record with its run's id beside the reason, or `null`.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { MeerkatClient } from "../dist/client.js";
import {
  MeerkatError,
  NO_ACTION_REASONS,
  isKnownNoActionReason,
} from "../dist/index.js";
import { DeferredSession, Session } from "../dist/session.js";

const METHOD = "session/no_action_record";
const RUN_ID = "01936f8b-0000-7000-8000-000000000042";
const OTHER_RUN_ID = "01936f8b-0000-7000-8000-000000000043";

function fakeClient(result) {
  const client = new MeerkatClient();
  const calls = [];
  client.request = async (method, params) => {
    calls.push({ method, params });
    assert.equal(method, METHOD);
    return structuredClone(result);
  };
  return { client, calls };
}

function sessionOver(client) {
  return new Session(client, { sessionId: "s-1", sessionRef: undefined });
}

describe("the no-action record read", () => {
  it("answers the record with its run id beside the reason", async () => {
    const { client, calls } = fakeClient({
      record: { run_id: RUN_ID, reason: "nothing_to_do" },
    });

    const record = await sessionOver(client).noActionRecord();

    // No run was named: the request carries the session and nothing else.
    assert.deepEqual(calls, [{ method: METHOD, params: { session_id: "s-1" } }]);
    assert.deepEqual(record, { run_id: RUN_ID, reason: "nothing_to_do" });
  });

  it("sends a named run and answers its record", async () => {
    const { client, calls } = fakeClient({
      record: { run_id: RUN_ID, reason: "already_done" },
    });

    const record = await sessionOver(client).noActionRecord({ runId: RUN_ID });

    assert.deepEqual(calls, [
      { method: METHOD, params: { session_id: "s-1", run_id: RUN_ID } },
    ]);
    assert.deepEqual(record, { run_id: RUN_ID, reason: "already_done" });
  });

  for (const [label, options] of [
    ["an empty options object", {}],
    ["an undefined run id", { runId: undefined }],
    ["a null run id", { runId: null }],
  ]) {
    it(`names no run for ${label}`, async () => {
      const { client, calls } = fakeClient({ record: null });
      await sessionOver(client).noActionRecord(options);
      assert.deepEqual(calls, [{ method: METHOD, params: { session_id: "s-1" } }]);
    });
  }

  for (const result of [{ record: null }, {}]) {
    it(`answers null when no record is on the answer: ${JSON.stringify(result)}`, async () => {
      const { client, calls } = fakeClient(result);
      const record = await sessionOver(client).noActionRecord({ runId: OTHER_RUN_ID });
      assert.equal(record, null);
      assert.deepEqual(calls, [
        { method: METHOD, params: { session_id: "s-1", run_id: OTHER_RUN_ID } },
      ]);
    });
  }

  it("keeps a reason this SDK does not know as received", async () => {
    const { client } = fakeClient({
      record: { run_id: RUN_ID, reason: "deferred_to_a_colleague" },
    });

    const record = await sessionOver(client).noActionRecord();

    assert.deepEqual(record, { run_id: RUN_ID, reason: "deferred_to_a_colleague" });
    assert.equal(isKnownNoActionReason(record.reason), false);
  });

  it("knows the five reasons in wire order", () => {
    assert.deepEqual(
      [...NO_ACTION_REASONS],
      ["nothing_to_do", "already_done", "not_addressed_to_me", "waiting_on_another", "superseded"],
    );
    for (const word of NO_ACTION_REASONS) {
      assert.equal(isKnownNoActionReason(word), true);
    }
    assert.equal(isKnownNoActionReason("Nothing_To_Do"), false);
    assert.equal(isKnownNoActionReason(""), false);
  });

  it("accepts members this SDK does not know and answers the two it does", async () => {
    const { client } = fakeClient({
      record: { run_id: RUN_ID, reason: "superseded", declared_at: "2026-01-01T00:00:00Z" },
      served_by: "a later server",
    });

    const record = await sessionOver(client).noActionRecord();

    assert.deepEqual(record, { run_id: RUN_ID, reason: "superseded" });
  });

  for (const malformed of [
    { record: "nothing_to_do" },
    { record: ["nothing_to_do"] },
    { record: 7 },
    { record: false },
    { record: {} },
    { record: { reason: "nothing_to_do" } },
    { record: { run_id: null, reason: "nothing_to_do" } },
    { record: { run_id: 7, reason: "nothing_to_do" } },
    { record: { run_id: "", reason: "nothing_to_do" } },
    { record: { run_id: RUN_ID } },
    { record: { run_id: RUN_ID, reason: null } },
    { record: { run_id: RUN_ID, reason: 7 } },
    { record: { run_id: RUN_ID, reason: { word: "nothing_to_do" } } },
  ]) {
    it(`refuses an unreadable record, never taking it for no record: ${JSON.stringify(malformed)}`, async () => {
      const { client } = fakeClient(malformed);
      await assert.rejects(sessionOver(client).noActionRecord(), (error) => {
        assert.ok(error instanceof MeerkatError);
        assert.equal(error.code, "INVALID_RESPONSE");
        assert.ok(error.message.startsWith("Invalid session/no_action_record response"));
        return true;
      });
    });
  }

  it("the client reads by session id", async () => {
    const { client, calls } = fakeClient({
      record: { run_id: RUN_ID, reason: "waiting_on_another" },
    });

    const unnamed = await client.noActionRecord("s-9");
    const named = await client.noActionRecord("s-9", { runId: RUN_ID });

    assert.deepEqual(calls, [
      { method: METHOD, params: { session_id: "s-9" } },
      { method: METHOD, params: { session_id: "s-9", run_id: RUN_ID } },
    ]);
    assert.deepEqual(unnamed, { run_id: RUN_ID, reason: "waiting_on_another" });
    assert.deepEqual(named, unnamed);
  });

  it("the deferred session reads the same way", async () => {
    const { client, calls } = fakeClient({ record: null });
    const deferred = new DeferredSession(client, "s-2");

    assert.equal(await deferred.noActionRecord(), null);
    assert.equal(await deferred.noActionRecord({ runId: RUN_ID }), null);
    assert.deepEqual(calls, [
      { method: METHOD, params: { session_id: "s-2" } },
      { method: METHOD, params: { session_id: "s-2", run_id: RUN_ID } },
    ]);
  });

  it("a server without the method surfaces method not found", async () => {
    // A server that does not serve the method answers method not found
    // (-32601). The wrapper sends the one call and the transport's error
    // reaches the caller unchanged: it is never read as "no record".
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method) => {
      calls.push(method);
      throw new MeerkatError("-32601", "Method not found: session/no_action_record");
    };

    await assert.rejects(sessionOver(client).noActionRecord(), (error) => {
      assert.ok(error instanceof MeerkatError);
      assert.equal(error.code, "-32601");
      assert.equal(error.message, "Method not found: session/no_action_record");
      return true;
    });
    assert.deepEqual(calls, [METHOD]);
  });
});
