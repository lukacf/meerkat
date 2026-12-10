/**
 * `MobHandle.releaseMember` against the member release contract
 * (`crates/meerkat-meta/tests/fixtures/release_member_contract_v1.json`, the
 * file the gateway rows and the Python SDK read too): the method name, the
 * request shape, the typed result, and a refusal that keeps the host's typed
 * data.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { RpcError } from "../src/errors.js";
import { MetaRuntime, MobHandle } from "../src/runtime.js";
import { parseMemberReleaseResult } from "../src/types.js";
import { runtimeConfig } from "./runtime-config.js";

type Refusal = { code: number; data: Record<string, unknown> };
type Contract = {
  method: string;
  request: Record<string, unknown>;
  request_in_a_member_made_mob: Record<string, unknown>;
  request_with_an_expected_session: { member_id: string; expected_session_id: string };
  send_in_a_member_made_mob: {
    method: string;
    member: { member_id: string; member_mob_id: string };
    result_keys: string[];
  };
  result: Record<string, unknown> & {
    reporting_members: Record<string, unknown>[];
  };
  result_with_a_keep_not_recorded: Record<string, unknown> & {
    keep_not_recorded: { reason: string };
  };
  result_of_a_stale_request: Record<string, unknown>;
  result_keys: string[];
  result_optional_keys: string[];
  release_words: string[];
  keep_not_recorded_reasons: string[];
  reporting_member_keys: string[];
  refusals: Record<string, Refusal>;
};

/** The contract's result as the SDK parses it. */
function parsedContractResult() {
  return {
    mobId: CONTRACT.result.mob_id,
    agentIdentity: CONTRACT.result.agent_identity,
    release: CONTRACT.result.release,
    sessionId: CONTRACT.result.session_id,
    keepNotRecorded: null,
    reportingMembers: CONTRACT.result.reporting_members.map((member) => ({
      mobId: member.mob_id,
      agentIdentity: member.agent_identity,
    })),
    mobKept: CONTRACT.result.mob_kept === true,
  };
}

const CONTRACT = JSON.parse(
  readFileSync(
    new URL(
      "../../../crates/meerkat-meta/tests/fixtures/release_member_contract_v1.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as Contract;

type Sent = { method: string; params?: Record<string, unknown> };

function handleAnswering(answer: (method: string) => unknown): {
  handle: MobHandle;
  sent: Sent[];
} {
  const rt = new MetaRuntime(runtimeConfig());
  (rt as any)._running = true;
  const sent: Sent[] = [];
  (rt as any)._rpc = async (method: string, params?: Record<string, unknown>) => {
    sent.push({ method, params });
    return answer(method);
  };
  return { handle: rt.mobHandle(), sent };
}

describe("MobHandle.releaseMember()", () => {
  it("sends the contract's method and request and parses its result", async () => {
    const { handle, sent } = handleAnswering(() => CONTRACT.result);

    const released = await handle.releaseMember(String(CONTRACT.request.member_id));

    assert.equal(sent.length, 1, "one call, and no retire or respawn beside it");
    assert.equal(sent[0].method, CONTRACT.method);
    assert.deepEqual(sent[0].params, CONTRACT.request);
    assert.deepEqual(released, parsedContractResult());
    assert.equal(released.reportingMembers.length, 1, "the contract names one reporting member");
  });

  it("names the member's mob when the member sits in a mob a member made", async () => {
    const { handle, sent } = handleAnswering(() => CONTRACT.result);
    const named = CONTRACT.request_in_a_member_made_mob;

    await handle.releaseMember(String(named.member_id), {
      memberMobId: String(named.member_mob_id),
    });

    assert.equal(sent.length, 1);
    assert.equal(sent[0].method, CONTRACT.method);
    assert.deepEqual(sent[0].params, named);
  });

  it("the send after a release names the member's mob too", async () => {
    const send = CONTRACT.send_in_a_member_made_mob;
    const { handle, sent } = handleAnswering(() => ({
      accepted: true,
      ...send.member,
      session_id: "s-1",
    }));

    const result = await handle.send(send.member.member_id, "the work again", {
      memberMobId: send.member.member_mob_id,
    });

    assert.equal(sent.length, 1);
    assert.equal(sent[0].method, send.method);
    assert.equal(sent[0].params?.member_id, send.member.member_id);
    assert.equal(sent[0].params?.member_mob_id, send.member.member_mob_id);
    assert.equal(result.accepted, true);
    assert.equal(result.memberId, send.member.member_id);
  });

  it("a send refuses attachments with a member's mob before any request", async () => {
    const send = CONTRACT.send_in_a_member_made_mob;
    const { handle, sent } = handleAnswering(() => ({ accepted: true }));

    await assert.rejects(
      () =>
        handle.send(send.member.member_id, "work", {
          memberMobId: send.member.member_mob_id,
          attachments: [new Uint8Array([1]) as never],
        }),
      (error: unknown) =>
        error instanceof TypeError && /attachments and memberMobId/.test(error.message),
    );
    assert.equal(sent.length, 0);
  });

  it("a send without a member mob names none", async () => {
    const send = CONTRACT.send_in_a_member_made_mob;
    const { handle, sent } = handleAnswering(() => ({ accepted: true }));

    await handle.send(send.member.member_id, "work");

    assert.equal("member_mob_id" in (sent[0].params ?? {}), false);
  });

  it("reads mob_kept, and an answer without it as false", () => {
    assert.equal(CONTRACT.result.mob_kept, true, "the contract's example keeps the mob");
    assert.equal(parseMemberReleaseResult(CONTRACT.result).mobKept, true);
    const { mob_kept: _dropped, ...older } = CONTRACT.result;
    assert.equal(parseMemberReleaseResult(older).mobKept, false);
    assert.equal(parseMemberReleaseResult({ ...older, mob_kept: "yes" }).mobKept, false);
  });

  it("reads exactly the contract's result keys", () => {
    const required = new Set(CONTRACT.result_keys);
    const listed = new Set([...CONTRACT.result_keys, ...CONTRACT.result_optional_keys]);
    for (const example of [
      CONTRACT.result,
      CONTRACT.result_with_a_keep_not_recorded,
      CONTRACT.result_of_a_stale_request,
    ]) {
      const keys = Object.keys(example);
      for (const key of required) {
        assert.ok(keys.includes(key), `an example lacks the required key ${key}`);
      }
      for (const key of keys) {
        assert.ok(listed.has(key), `an example holds the unlisted key ${key}`);
      }
    }
    for (const member of CONTRACT.result.reporting_members) {
      assert.deepEqual(Object.keys(member).sort(), [...CONTRACT.reporting_member_keys].sort());
    }
    assert.deepEqual(parseMemberReleaseResult(CONTRACT.result), parsedContractResult());
  });

  it("reads what the call did and the member's session", () => {
    const released = parseMemberReleaseResult(CONTRACT.result);
    assert.equal(released.release, "released");
    assert.equal(released.sessionId, CONTRACT.result.session_id);
    assert.equal(released.keepNotRecorded, null);

    const stale = parseMemberReleaseResult(CONTRACT.result_of_a_stale_request);
    assert.equal(stale.release, "stale");
    assert.equal(stale.sessionId, null);
    assert.equal(stale.mobKept, false);
    assert.deepEqual(stale.reportingMembers, []);
  });

  it("reads a keep that was not recorded and why", () => {
    const answer = CONTRACT.result_with_a_keep_not_recorded;
    const released = parseMemberReleaseResult(answer);
    assert.equal(released.release, "released");
    assert.equal(released.mobKept, false);
    assert.equal(released.keepNotRecorded, answer.keep_not_recorded.reason);
    assert.ok(CONTRACT.keep_not_recorded_reasons.includes(answer.keep_not_recorded.reason));
  });

  it("keeps the host's words as sent, a later host's among them", () => {
    for (const word of [...CONTRACT.release_words, "a_word_of_a_later_host"]) {
      assert.equal(parseMemberReleaseResult({ ...CONTRACT.result, release: word }).release, word);
    }
    for (const reason of [...CONTRACT.keep_not_recorded_reasons, "a_reason_of_a_later_host"]) {
      assert.equal(
        parseMemberReleaseResult({
          ...CONTRACT.result_with_a_keep_not_recorded,
          keep_not_recorded: { reason },
        }).keepNotRecorded,
        reason,
      );
    }
  });

  it("reads an answer without the new fields as empty, and odd ones as absent", () => {
    const { release: _release, session_id: _session, ...older } = CONTRACT.result;
    const parsed = parseMemberReleaseResult(older);
    assert.equal(parsed.release, "");
    assert.equal(parsed.sessionId, null);
    assert.equal(parsed.keepNotRecorded, null);
    const odd = parseMemberReleaseResult({
      ...older,
      release: 7,
      session_id: 7,
      keep_not_recorded: "record_failed",
    });
    assert.equal(odd.release, "");
    assert.equal(odd.sessionId, null);
    assert.equal(odd.keepNotRecorded, null);
  });

  it("sends the session it expects", async () => {
    const { handle, sent } = handleAnswering(() => CONTRACT.result_of_a_stale_request);
    const asked = CONTRACT.request_with_an_expected_session;

    const released = await handle.releaseMember(asked.member_id, {
      expectedSessionId: asked.expected_session_id,
    });

    assert.deepEqual(sent[0].params, asked);
    assert.equal(released.release, "stale");
  });

  it("an answer without the listing parses as nobody reporting", () => {
    assert.deepEqual(
      parseMemberReleaseResult({ mob_id: "mob-1", agent_identity: "worker-1" }).reportingMembers,
      [],
    );
  });

  for (const [name, refusal] of Object.entries(CONTRACT.refusals)) {
    it(`keeps the typed data of the ${name} refusal`, async () => {
      const { handle } = handleAnswering((method) => {
        throw new RpcError(refusal.code, "refused", "1", method, refusal.data);
      });

      await assert.rejects(
        handle.releaseMember(String(CONTRACT.request.member_id)),
        (error: unknown) => {
          assert.ok(error instanceof RpcError);
          assert.equal(error.code, refusal.code);
          assert.equal(error.method, CONTRACT.method);
          assert.deepEqual(error.data, refusal.data);
          return true;
        },
      );
    });
  }

  it("a work-in-flight refusal says it may be retried and that authority is retained", () => {
    const data = CONTRACT.refusals.work_in_flight.data;
    assert.equal(data.kind, "mob_lifecycle_operation_pending");
    assert.equal(data.retryable, true);
    assert.equal(data.authority_retained, true);
  });
});
