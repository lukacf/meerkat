/**
 * The member inbox read (`mob/member_inbox`): the wrapper sends the exact
 * RPC literal, and its parser keeps a part's three states apart (observed,
 * not observed with its cause, hidden), keeps the words that may grow, and
 * refuses an answer whose part names none of the three.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { MeerkatClient } from "../dist/client.js";
import {
  MeerkatError,
  MEMBER_INBOX_PART_STATES,
  MEMBER_INBOX_PARTS,
  memberInboxIsComplete,
  memberInboxPartValue,
} from "../dist/index.js";
import { Mob } from "../dist/mob.js";
import { parseMemberInbox } from "../dist/member-inbox.js";

const METHOD = "mob/member_inbox";
const CONTEXT = "Invalid mob/member_inbox response";
const CLOCK = "2026-01-02T03:04:05.006Z";
const SCOUT = { kind: "member", agent_identity: "scout" };

const COMPLETE_ANSWER = {
  mob_id: "mob-1",
  agent_identity: "desk",
  completeness: "complete",
  queued: {
    state: "observed",
    value: [{ from: SCOUT, kind: "request", interaction_id: "i-1", queued_at: CLOCK }],
  },
  waiting: {
    state: "observed",
    value: [
      {
        input_id: "in-1",
        from: { kind: "peer", peer_id: "peer-1", display_name: "Outside" },
        phase: "queued",
        admitted_at: CLOCK,
        updated_at: CLOCK,
        admission_sequence: 7,
      },
    ],
  },
  running: { state: "observed", value: [] },
  delivered: {
    state: "observed",
    value: [
      {
        from: SCOUT,
        kind: "message",
        interaction_id: "i-0",
        queued_at: CLOCK,
        delivered_at: CLOCK,
        outcome: { by: "runtime", answer: "accepted" },
        input_id: "in-0",
      },
      { from: { kind: "no_peer" }, kind: "plain_event", outcome: { by: "control" } },
    ],
  },
  ended: {
    state: "observed",
    value: [
      {
        input_id: "in-0",
        from: { kind: "not_known" },
        phase: "abandoned",
        admitted_at: CLOCK,
        updated_at: CLOCK,
        admission_sequence: 6,
        outcome: {
          outcome_type: "abandoned",
          reason: { max_attempts_exhausted: { attempts: 3 } },
        },
      },
    ],
  },
  senders: [
    {
      from: SCOUT,
      queued: { state: "observed", value: 1 },
      waiting: { state: "observed", value: 0 },
      running: { state: "observed", value: 0 },
      delivered_kept: { state: "observed", value: 1 },
    },
  ],
};

const RESTRICTED_ANSWER = {
  mob_id: "mob-1",
  agent_identity: "desk",
  completeness: "may_be_incomplete",
  queued: { state: "observed", value: [] },
  waiting: { state: "not_observed", cause: "no_runtime_adapter" },
  running: { state: "not_observed", cause: "no_runtime_adapter" },
  delivered: { state: "hidden" },
  ended: { state: "hidden" },
  senders: [
    {
      from: SCOUT,
      queued: { state: "observed", value: 0 },
      waiting: { state: "not_observed", cause: "no_runtime_adapter" },
      running: { state: "not_observed", cause: "no_runtime_adapter" },
      delivered_kept: { state: "hidden" },
    },
  ],
};

// A member that is not built: nothing was read, so the answer names no
// senders at all. An absent list is not an empty one.
const UNREAD_ANSWER = {
  mob_id: "mob-1",
  agent_identity: "desk",
  completeness: "complete",
  queued: { state: "not_observed", cause: "member_not_built" },
  waiting: { state: "not_observed", cause: "member_not_built" },
  running: { state: "not_observed", cause: "member_not_built" },
  delivered: { state: "not_observed", cause: "member_not_built" },
  ended: { state: "not_observed", cause: "member_not_built" },
};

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

function mobOver(client) {
  return new Mob(client, "mob-1");
}

// A copy of `answer` with the member at `path` set to `value`, or removed
// when `value` is the REMOVED marker.
const REMOVED = Symbol("removed");
function withMember(answer, path, value) {
  const changed = structuredClone(answer);
  let target = changed;
  for (const key of path.slice(0, -1)) target = target[key];
  const last = path[path.length - 1];
  if (value === REMOVED) delete target[last];
  else target[last] = value;
  return changed;
}

describe("the member inbox read", () => {
  it("names the mob and the member and no caller", async () => {
    const { client, calls } = fakeClient(COMPLETE_ANSWER);

    await mobOver(client).memberInbox("desk");
    await mobOver(client).memberInbox("desk", { endedTail: 4 });
    await mobOver(client).memberInbox("desk", { endedTail: undefined });
    await mobOver(client).memberInbox("desk", { endedTail: null });
    await client.mobMemberInbox("mob-1", "desk", { endedTail: 0 });

    const bare = { mob_id: "mob-1", agent_identity: "desk" };
    assert.deepEqual(calls, [
      { method: METHOD, params: bare },
      { method: METHOD, params: { ...bare, ended_tail: 4 } },
      { method: METHOD, params: bare },
      { method: METHOD, params: bare },
      { method: METHOD, params: { ...bare, ended_tail: 0 } },
    ]);
  });

  it("returns a complete answer row by row", async () => {
    const { client } = fakeClient(COMPLETE_ANSWER);

    const inbox = await mobOver(client).memberInbox("desk");

    assert.deepEqual(inbox, COMPLETE_ANSWER);
    assert.equal(memberInboxIsComplete(inbox), true);
    // Observed and empty: an empty list, which is not "hidden" and not "unread".
    assert.deepEqual(memberInboxPartValue(inbox.running), []);
    assert.equal(memberInboxPartValue(inbox.queued).length, 1);
    // The runtime's own form of the end, kept whole.
    assert.deepEqual(memberInboxPartValue(inbox.ended)[0].outcome, {
      outcome_type: "abandoned",
      reason: { max_attempts_exhausted: { attempts: 3 } },
    });
    assert.equal(memberInboxPartValue(inbox.senders[0].delivered_kept), 1);
  });

  it("keeps hidden and unread parts apart from empty and zero", async () => {
    const { client } = fakeClient(RESTRICTED_ANSWER);

    const inbox = await mobOver(client).memberInbox("desk");

    assert.deepEqual(inbox, RESTRICTED_ANSWER);
    assert.equal(memberInboxIsComplete(inbox), false);
    assert.deepEqual(memberInboxPartValue(inbox.queued), []);
    // Not read: the cause is kept, and no value is made up.
    assert.equal(memberInboxPartValue(inbox.waiting), undefined);
    assert.equal(inbox.waiting.cause, "no_runtime_adapter");
    assert.equal("value" in inbox.waiting, false);
    // Hidden: no value either.
    assert.equal(memberInboxPartValue(inbox.delivered), undefined);
    assert.equal("value" in inbox.delivered, false);
    assert.equal(memberInboxPartValue(inbox.senders[0].delivered_kept), undefined);
    // The three states stay three.
    const states = Object.fromEntries(MEMBER_INBOX_PARTS.map((name) => [name, inbox[name].state]));
    assert.deepEqual(states, {
      queued: "observed",
      waiting: "not_observed",
      running: "not_observed",
      delivered: "hidden",
      ended: "hidden",
    });
    assert.deepEqual(new Set(Object.values(states)), new Set(MEMBER_INBOX_PART_STATES));
  });

  it("gives a sender no number for a part that was not read", async () => {
    const { client } = fakeClient(RESTRICTED_ANSWER);
    const [sender] = (await mobOver(client).memberInbox("desk")).senders;
    assert.equal(memberInboxPartValue(sender.queued), 0);
    assert.deepEqual(sender.waiting, { state: "not_observed", cause: "no_runtime_adapter" });
    assert.equal(memberInboxPartValue(sender.waiting), undefined);
    assert.equal(memberInboxPartValue(sender.running), undefined);
  });

  it("names no senders for an inbox that was not read", async () => {
    const { client } = fakeClient(UNREAD_ANSWER);
    const inbox = await mobOver(client).memberInbox("desk");
    // No sender list at all: not an empty one.
    assert.equal("senders" in inbox, false);
    assert.deepEqual(inbox, UNREAD_ANSWER);
    // An empty list is another answer: senders were looked for, none was seen.
    const looked = parseMemberInbox({ ...structuredClone(COMPLETE_ANSWER), senders: [] }, CONTEXT);
    assert.deepEqual(looked.senders, []);
  });

  for (const [path, value] of [
    // A part that names no state, or one this SDK does not know.
    [["queued"], { value: [] }],
    [["queued"], { state: "withheld" }],
    [["queued"], { state: "withheld", value: [] }],
    [["delivered"], { state: "Hidden" }],
    [["ended"], { state: null }],
    [["running"], []],
    [["running"], null],
    [["waiting"], REMOVED],
    // A state without what it carries.
    [["queued"], { state: "observed" }],
    [["queued"], { state: "observed", value: null }],
    [["queued"], { state: "observed", value: {} }],
    [["waiting"], { state: "not_observed" }],
    [["waiting"], { state: "not_observed", cause: 7 }],
    // A count part.
    [["senders", 0, "delivered_kept"], { state: "observed" }],
    [["senders", 0, "delivered_kept"], { state: "observed", value: -1 }],
    [["senders", 0, "delivered_kept"], { state: "observed", value: 1.5 }],
    [["senders", 0, "delivered_kept"], { state: "observed", value: true }],
    [["senders", 0, "delivered_kept"], { state: "counted", value: 1 }],
    [["senders", 0, "delivered_kept"], REMOVED],
    [["senders", 0, "queued"], "1"],
    // A sender's count is a part in one of the three states, never a
    // bare number: a bare number could be a zero said of an unread part.
    [["senders", 0, "queued"], 1],
    [["senders", 0, "waiting"], 0],
    [["senders", 0, "running"], 0],
    [["senders", 0, "waiting"], REMOVED],
    [["senders", 0, "running"], { state: "counted", value: 0 }],
    [["senders"], {}],
    [["senders"], "none"],
    // Rows.
    [["queued", "value", 0], "request"],
    [["queued", "value", 0, "from"], REMOVED],
    [["queued", "value", 0, "from"], { agent_identity: "scout" }],
    [["queued", "value", 0, "from"], { kind: "member" }],
    [["queued", "value", 0, "kind"], 7],
    [["waiting", "value", 0, "input_id"], REMOVED],
    [["waiting", "value", 0, "phase"], null],
    [["waiting", "value", 0, "admission_sequence"], "7"],
    [["ended", "value", 0, "outcome"], "abandoned"],
    [["ended", "value", 0, "outcome"], { reason: "stopped" }],
    [["delivered", "value", 0, "outcome"], REMOVED],
    [["delivered", "value", 0, "outcome"], { answer: "accepted" }],
    [["delivered", "value", 0, "outcome"], { by: "runtime" }],
    // The answer itself.
    [["completeness"], REMOVED],
    [["completeness"], true],
    [["mob_id"], 7],
    [["agent_identity"], REMOVED],
  ]) {
    const label = `${path.join(".")} = ${value === REMOVED ? "(removed)" : JSON.stringify(value)}`;
    it(`refuses an answer it cannot read: ${label}`, () => {
      assert.throws(
        () => parseMemberInbox(withMember(COMPLETE_ANSWER, path, value), CONTEXT),
        (error) => {
          assert.ok(error instanceof MeerkatError);
          assert.equal(error.code, "INVALID_RESPONSE");
          assert.ok(error.message.startsWith(CONTEXT));
          return true;
        },
      );
    });
  }

  it("reads the answer it refuses when it is left whole", () => {
    // The contrast for the refusals above: the same answer, unchanged, reads.
    assert.equal(parseMemberInbox(structuredClone(COMPLETE_ANSWER), CONTEXT).mob_id, "mob-1");
    assert.equal(parseMemberInbox(withMember(COMPLETE_ANSWER, ["mob_id"], "m"), CONTEXT).mob_id, "m");
  });

  it("keeps words this SDK does not know and never reads them as complete", () => {
    const answer = structuredClone(COMPLETE_ANSWER);
    answer.completeness = "complete_for_this_host";
    answer.waiting = { state: "not_observed", cause: "member_on_another_host" };
    answer.queued.value[0].kind = "receipt";
    answer.queued.value[0].from = { kind: "schedule", schedule_id: "s-1" };
    answer.ended.value[0].phase = "handed_over";
    answer.ended.value[0].outcome = { outcome_type: "handed_over", to: "x" };
    answer.delivered.value[0].outcome = { by: "relay", to: "elsewhere" };
    answer.delivered.value[1].outcome = { by: "runtime", answer: "deferred" };

    const inbox = parseMemberInbox(structuredClone(answer), CONTEXT);

    assert.deepEqual(inbox, answer);
    assert.equal(memberInboxIsComplete(inbox), false);
  });

  it("leaves out members this SDK does not know, and nothing is a total", () => {
    const answer = structuredClone(RESTRICTED_ANSWER);
    answer.total = 9;
    answer.left_out = 2;
    answer.queued.total = 9;
    answer.delivered.value = [{ from: SCOUT }];
    answer.senders[0].sent_ever = 40;

    const inbox = parseMemberInbox(answer, CONTEXT);

    // A hidden part stays hidden, whatever stands beside its state.
    assert.deepEqual(inbox, RESTRICTED_ANSWER);
    assert.deepEqual(Object.keys(inbox).sort(), [
      "agent_identity",
      "completeness",
      "delivered",
      "ended",
      "mob_id",
      "queued",
      "running",
      "senders",
      "waiting",
    ]);
  });

  it("gives a part in no known state no value", () => {
    assert.equal(memberInboxPartValue({ state: "observed", value: 0 }), 0);
    assert.equal(memberInboxPartValue({ state: "hidden" }), undefined);
    assert.equal(memberInboxPartValue({ state: "not_observed", cause: "x" }), undefined);
    for (const part of [{ state: "withheld", value: [] }, { value: [] }, [], null, undefined]) {
      assert.throws(() => memberInboxPartValue(part));
    }
  });

  for (const [code, message] of [
    ["-32602", "member not found: kept"],
    ["-32601", "Method not found: mob/member_inbox"],
  ]) {
    it(`hands the server's refusal on unchanged: ${code}`, async () => {
      // A member the mob does not hold and a member the caller is not shown
      // are refused by the server with one error; the wrapper sends the one
      // call and hands the error on. The same for method not found.
      const client = new MeerkatClient();
      const calls = [];
      client.request = async (method) => {
        calls.push(method);
        throw new MeerkatError(code, message);
      };

      await assert.rejects(mobOver(client).memberInbox("kept"), (error) => {
        assert.ok(error instanceof MeerkatError);
        assert.equal(error.code, code);
        assert.equal(error.message, message);
        return true;
      });
      assert.deepEqual(calls, [METHOD]);
    });
  }
});
