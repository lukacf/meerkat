/**
 * An agent's alerts to a person, read and acknowledged through the SDK.
 *
 * `MobHandle.gatingAlerts()` reads the open alerts (`meta/gating/alerts`) and
 * `MobHandle.gatingAcknowledge()` acknowledges one through
 * `meta/gating/decide`. The transport is mocked: each row says what leaves
 * the SDK and how the gateway's answer is read.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";

import {
  MetaRuntime,
  MobHandle,
  RpcError,
  parseGatingAlert,
  parseGatingAlertResult,
} from "../dist/index.js";
import type { GatingAlert, GatingAlertResult } from "../dist/index.js";
import { runtimeConfig } from "./runtime-config.js";

interface RpcCall {
  method: string;
  params?: Record<string, unknown>;
}

/** A handle over a transport that records each request and answers it. */
function mockHandle(
  answer: (method: string, params?: Record<string, unknown>) => unknown = () => ({}),
): { handle: MobHandle; calls: RpcCall[] } {
  const rt = new MetaRuntime(runtimeConfig());
  (rt as any)._running = true;
  const calls: RpcCall[] = [];
  (rt as any)._rpc = async (method: string, params?: Record<string, unknown>) => {
    calls.push({ method, params });
    return answer(method, params);
  };
  return { handle: rt.mobHandle(), calls };
}

const pendingId = `decision:${"a".repeat(64)}`;
const digest = `sha256:${"b".repeat(64)}`;
const wire = {
  pending_id: pendingId,
  origin: { identity: "control" },
  text: "The nightly export stopped at row 1200.",
  created_at_ms: 1720000000000,
  deadline_at_ms: 1720003600000,
  subject_digest: digest,
};
const acknowledgedWire = {
  pending_id: pendingId,
  kind: "alert",
  outcome: "acknowledged",
  decided_at_ms: 1720000000123,
};

describe("an agent's alerts, read and acknowledged", () => {
  it("gatingAlerts() sends meta/gating/alerts and ignores a member it does not know", async () => {
    const { handle, calls } = mockHandle(() => ({
      alerts: [
        { ...wire, later_member: { ignored: true } },
        {
          pending_id: `decision:${"c".repeat(64)}`,
          text: "Disk at 95 percent.",
          subject_digest: `sha256:${"d".repeat(64)}`,
        },
      ],
      later_list: [],
    }));

    const alerts: GatingAlert[] = await handle.gatingAlerts();

    assert.deepEqual(calls, [{ method: "meta/gating/alerts", params: undefined }]);
    assert.equal(alerts.length, 2);
    assert.deepEqual(alerts[0], {
      pendingId,
      origin: { identity: "control", conversationId: null, interactionId: null },
      text: "The nightly export stopped at row 1200.",
      createdAtMs: 1720000000000,
      deadlineAtMs: 1720003600000,
      subjectDigest: digest,
    });
    // Optional members absent: no origin and no times.
    assert.equal(alerts[1].text, "Disk at 95 percent.");
    assert.equal(alerts[1].origin, null);
    assert.equal(alerts[1].createdAtMs, null);
    assert.equal(alerts[1].deadlineAtMs, null);
  });

  it("gatingAlerts() reads an answer without alerts as empty", async () => {
    for (const answer of [{ alerts: [] }, {}]) {
      const { handle, calls } = mockHandle(() => answer);
      assert.deepEqual(await handle.gatingAlerts(), []);
      assert.deepEqual(calls, [{ method: "meta/gating/alerts", params: undefined }]);
    }
  });

  it("gatingAlerts() does not read the question sets", async () => {
    const { handle, calls } = mockHandle((method) =>
      method === "meta/gating/alerts" ? { alerts: [wire] } : { question_sets: [] },
    );

    assert.deepEqual((await handle.gatingAlerts()).map((alert) => alert.pendingId), [pendingId]);
    assert.deepEqual(await handle.gatingQuestions(), []);
    assert.deepEqual(
      calls.map((call) => call.method),
      ["meta/gating/alerts", "meta/gating/questions"],
    );
  });

  it("gatingAcknowledge() approves with the presented digest and no answers", async () => {
    const { handle, calls } = mockHandle(() => acknowledgedWire);

    const result: GatingAlertResult = await handle.gatingAcknowledge(pendingId, {
      approverId: "desk",
      presentedDigest: digest,
    });

    assert.deepEqual(calls, [{
      method: "meta/gating/decide",
      params: {
        pending_id: pendingId,
        decision: "approve",
        approver_id: "desk",
        presented_digest: digest,
      },
    }]);
    assert.deepEqual(result, {
      pendingId,
      kind: "alert",
      outcome: "acknowledged",
      decidedAtMs: 1720000000123,
      acknowledged: true,
    });
  });

  it("gatingAcknowledge() reads an answer without its time", async () => {
    const { handle } = mockHandle(() => ({
      pending_id: pendingId,
      kind: "alert",
      outcome: "acknowledged",
      later_member: 1,
    }));

    const result = await handle.gatingAcknowledge(pendingId, {
      approverId: "desk",
      presentedDigest: digest,
    });

    assert.equal(result.acknowledged, true);
    assert.equal(result.decidedAtMs, null);
  });

  it("an answer of another kind or outcome is not an acknowledgement", async () => {
    const others: Array<[string, string]> = [
      ["question_set", "answered"],
      ["question_set", "acknowledged"],
      ["alert", "timed_out"],
      ["alert", "withdrawn"],
      ["alert", "a_later_outcome"],
    ];
    for (const [kind, outcome] of others) {
      const { handle } = mockHandle(() => ({
        pending_id: pendingId,
        kind,
        outcome,
        decided_at_ms: 1720000000123,
      }));

      const result = await handle.gatingAcknowledge(pendingId, {
        approverId: "desk",
        presentedDigest: digest,
      });

      // The gateway's words are kept; they are not read as an acknowledgement.
      assert.deepEqual([result.kind, result.outcome], [kind, outcome]);
      assert.equal(result.acknowledged, false);
    }
  });

  it("a refused acknowledgement is the gateway's invalid params error", async () => {
    const { handle, calls } = mockHandle((method) => {
      throw new RpcError(-32602, "gating decision failed", "r-1", method);
    });

    await assert.rejects(
      () => handle.gatingAcknowledge(pendingId, { approverId: "desk", presentedDigest: digest }),
      (err: unknown) =>
        err instanceof RpcError &&
        err.constructor === RpcError &&
        err.code === -32602 &&
        err.method === "meta/gating/decide" &&
        err.message === "gating decision failed",
    );
    assert.equal(calls.length, 1);
  });

  it("the handle offers no call that rejects an alert", () => {
    const names = Object.getOwnPropertyNames(MobHandle.prototype);
    assert.deepEqual(
      names.filter((name) => /alert/i.test(name)),
      ["gatingAlerts"],
    );
    assert.equal(names.includes("gatingAcknowledge"), true);
  });

  it("the parsers read the wire forms alone", () => {
    assert.deepEqual(parseGatingAlert(wire), {
      pendingId,
      origin: { identity: "control", conversationId: null, interactionId: null },
      text: "The nightly export stopped at row 1200.",
      createdAtMs: 1720000000000,
      deadlineAtMs: 1720003600000,
      subjectDigest: digest,
    });
    assert.equal(parseGatingAlertResult(acknowledgedWire).acknowledged, true);
    assert.equal(parseGatingAlertResult({ ...acknowledgedWire, kind: "question_set" }).acknowledged, false);
    assert.equal(parseGatingAlertResult({}).acknowledged, false);
  });
});
