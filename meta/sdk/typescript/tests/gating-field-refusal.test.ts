/**
 * A decide the gateway refused for one field of its request.
 *
 * `meta/gating/decide` answers a request for an open question set or alert
 * that is at fault in one field with invalid params (`-32602`) and typed data
 * that names the field and the rule it breaks. Nothing is decided or recorded
 * for such a request, and the same `pending_id` takes the corrected one. The
 * SDK rejects with `DecisionFieldInvalidError`, whose field names and rules
 * are closed vocabularies; an answer that names a field or a rule outside
 * them, and every other `-32602` answer of a decide, stays a plain
 * `RpcError`. The transport is scripted: each row says how the gateway's
 * answer is read and what a corrected request sends.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import * as errors from "../src/errors.js";
import { RpcError } from "../src/errors.js";
import type { GatingQuestionAnswer } from "../src/types.js";
import { runtimeConfig } from "./runtime-config.js";

type Refusal = { field: string; questionId: string | null; reason: string };
/** The names this change adds, read so that a row fails where one is missing. */
const added = errors as unknown as {
  DECISION_FIELD_INVALID_KIND?: string;
  DECISION_FIELD_NAMES?: ReadonlySet<string>;
  DECISION_FIELD_REASONS?: ReadonlySet<string>;
  parseDecisionFieldRefusal?: (data: unknown) => Refusal | null;
  DecisionFieldInvalidError?: new (...args: never[]) => RpcError & Refusal & { refusal: Refusal };
};

type Reply = { result: unknown } | { error: Record<string, unknown> };

async function scriptedHandle(replies: Reply[]) {
  const { MetaRuntime } = await import("../src/runtime.js");
  const rt = new MetaRuntime(runtimeConfig());
  const queue = [...replies];
  const sent: Array<{ method: string; params: Record<string, unknown> }> = [];
  (rt as unknown as Record<string, unknown>)._running = true;
  (rt as unknown as Record<string, unknown>)._transport = {
    sendAsync: async (request: Record<string, unknown>) => {
      await Promise.resolve();
      const method = String(request.method);
      sent.push({ method, params: request.params as Record<string, unknown> });
      const reply = queue.shift();
      if (reply === undefined) throw new Error(`unscripted ${method}`);
      return { jsonrpc: "2.0", id: request.id, ...reply };
    },
  };
  return { handle: rt.mobHandle(), sent };
}

const pendingId = `decision:${"a".repeat(64)}`;
const digest = `sha256:${"b".repeat(64)}`;
const sentence = "Invalid params: the question `region` has no choice `mars`";
const answeredWire = {
  pending_id: pendingId,
  kind: "question_set",
  outcome: "answered",
  decided_at_ms: 1720000000123,
};
const FIELD_NAMES = ["decision", "presented_digest", "answers", "answer", "approver_id", "reason"];
const FIELD_REASONS = [
  "required",
  "malformed",
  "not_accepted",
  "no_answers",
  "unknown_question",
  "repeated_question",
  "unanswered_given",
  "unknown_choice",
  "free_text_not_allowed",
  "empty_free_text",
  "free_text_too_long",
];

/** The gateway's answer to a request at fault in one field. */
function refused(field?: unknown, reason?: unknown, message = sentence): Reply {
  return {
    error: {
      code: -32602,
      message,
      data: {
        kind: "decision_field_invalid",
        ...(field === undefined ? {} : { field }),
        ...(reason === undefined ? {} : { reason }),
      },
    },
  };
}

/** What a decide of the set rejects with, for the gateway's answer `reply`. */
async function rejection(reply: Reply): Promise<unknown> {
  const { handle } = await scriptedHandle([reply]);
  return handle
    .gatingDismiss(pendingId, { approverId: "desk", presentedDigest: digest })
    .then(
      () => assert.fail("the decide was refused"),
      (error: unknown) => error,
    );
}

/** The typed refusal, or a failed row where the error is not one. */
function typed(error: unknown) {
  const DecisionFieldInvalidError = added.DecisionFieldInvalidError;
  assert.ok(DecisionFieldInvalidError, "DecisionFieldInvalidError is exported");
  assert.ok(error instanceof DecisionFieldInvalidError, `a DecisionFieldInvalidError: ${String(error)}`);
  return error;
}

/**
 * The wire tokens of a closed enum of the gateway, as its declaration lists
 * the variants (`pub(crate) enum <name> { Variant, ... }`): each variant's
 * name in snake case, which is how the gateway writes it.
 */
function wireTokens(source: string, name: string): string[] {
  const declared = source.split(`pub(crate) enum ${name} {`);
  assert.equal(declared.length, 2, `enum ${name} is not declared exactly once`);
  const body = declared[1].split("\n}\n")[0];
  const variants = [...body.matchAll(/^ {4}([A-Z][A-Za-z]+)\b/gm)].map((match) => match[1]);
  assert.ok(variants.length > 0, `enum ${name} declares no variant`);
  return variants.map((variant) => variant.replace(/(?<!^)(?=[A-Z])/g, "_").toLowerCase());
}

describe("a decide the gateway refused for one field", () => {
  it("the reader of an enum reads each variant once, in snake case", () => {
    // The reader's own row: doc lines and a variant's members are not
    // variants, and a second declaration of the enum fails.
    const source =
      "pub(crate) enum Kind {\n" +
      "    /// One. Not a variant: Two.\n" +
      "    One,\n" +
      "    TwoWords { member_id: String },\n" +
      "    /// The last.\n" +
      "    ThreeLongWords,\n" +
      "}\n" +
      "\n" +
      "pub(crate) enum Other {\n" +
      "    Four,\n" +
      "}\n";
    assert.deepEqual(wireTokens(source, "Kind"), ["one", "two_words", "three_long_words"]);
    assert.deepEqual(wireTokens(source, "Other"), ["four"]);
    assert.throws(() => wireTokens(source + source, "Kind"), /is not declared exactly once/);
    assert.throws(() => wireTokens(source, "Missing"), /is not declared exactly once/);
  });

  it("the field names and the rules are the gateway's closed vocabularies", () => {
    assert.equal(added.DECISION_FIELD_INVALID_KIND, "decision_field_invalid");
    assert.deepEqual([...(added.DECISION_FIELD_NAMES ?? [])].sort(), [...FIELD_NAMES].sort());
    assert.deepEqual([...(added.DECISION_FIELD_REASONS ?? [])].sort(), [...FIELD_REASONS].sort());
    const source = readFileSync(
      new URL("../../../crates/meerkat-meta/src/ask_user/decide_field.rs", import.meta.url),
      "utf-8",
    );
    assert.ok(
      source.includes('DECISION_FIELD_INVALID_KIND: &str = "decision_field_invalid";'),
      "the gateway writes the kind the SDK reads",
    );
    assert.deepEqual(
      wireTokens(source, "DecideField"),
      FIELD_NAMES,
      "DECISION_FIELD_NAMES and the gateway's DecideField differ: a field is added or " +
        "removed in both, and the change is Breaking",
    );
    assert.deepEqual(
      wireTokens(source, "DecideFieldReason"),
      FIELD_REASONS,
      "DECISION_FIELD_REASONS and the gateway's DecideFieldReason differ: a rule is added " +
        "or removed in both, and the change is Breaking",
    );
  });

  it("a field refusal is typed with the field, the question and the rule", async () => {
    const error = typed(
      await rejection(refused({ name: "answer", question_id: "region" }, "unknown_choice")),
    );
    assert.equal(error.name, "DecisionFieldInvalidError");
    assert.ok(error instanceof RpcError);
    assert.equal(error.code, -32602);
    assert.equal(error.message, sentence);
    assert.equal(error.method, "meta/gating/decide");
    assert.deepEqual([error.field, error.questionId, error.reason], ["answer", "region", "unknown_choice"]);
    assert.deepEqual(error.refusal, { field: "answer", questionId: "region", reason: "unknown_choice" });
    // The gateway's data is kept as it was sent.
    assert.deepEqual(error.data, {
      kind: "decision_field_invalid",
      field: { name: "answer", question_id: "region" },
      reason: "unknown_choice",
    });
  });

  it("a field of the request is named without a question, and every rule by its name", async () => {
    for (const name of FIELD_NAMES.filter((field) => field !== "answer")) {
      const error = typed(await rejection(refused({ name }, "required")));
      assert.deepEqual([error.field, error.questionId, error.reason], [name, null, "required"]);
    }
    for (const reason of FIELD_REASONS) {
      assert.equal(typed(await rejection(refused({ name: "answers" }, reason))).reason, reason);
    }
    // Only an answer carries a question.
    const stray = typed(await rejection(refused({ name: "answers", question_id: "region" }, "malformed")));
    assert.deepEqual([stray.field, stray.questionId], ["answers", null]);
  });

  it("a field or a rule this SDK does not list stays the plain error, the gateway's data kept", async () => {
    // A later gateway may name a field or a rule this SDK does not list. Its
    // answer is read as the refusal it was before fields were named: the
    // plain error, never a typed one that reads the token as another, and
    // never a failure to read the answer.
    const unlisted: Array<[unknown, unknown]> = [
      // A rule a later gateway writes, for a field this SDK lists.
      [{ name: "answer", question_id: "region" }, "too_many_words"],
      // A field a later gateway writes, with a rule this SDK lists.
      [{ name: "attachment", later_member: 1 }, "unknown_choice"],
      // Both.
      [{ name: "attachment" }, "too_many_words"],
      // No field, no rule, or members of another type.
      [undefined, undefined],
      [undefined, "required"],
      [{ name: "answers" }, undefined],
      [{ name: 7, question_id: ["region"] }, "required"],
      ["answers", "required"],
      [["answers"], "required"],
      [{ name: "answers" }, { kind: "required" }],
      [{ name: "answers" }, "Required"],
      // An answer that does not say which question it answers.
      [{ name: "answer" }, "unknown_choice"],
      [{ name: "answer", question_id: 7 }, "unknown_choice"],
    ];
    for (const [field, reason] of unlisted) {
      const reply = refused(field, reason);
      const error = await rejection(reply);
      const sent = (reply as { error: { data: unknown } }).error.data;
      assert.ok(error instanceof RpcError, String(error));
      assert.equal(error.constructor, RpcError, `the plain error for ${JSON.stringify(sent)}`);
      assert.equal(error.code, -32602);
      assert.equal(error.message, sentence);
      assert.equal(error.method, "meta/gating/decide");
      assert.deepEqual(error.data, sent);
      assert.equal(added.parseDecisionFieldRefusal?.(sent), null);
    }
    assert.equal(added.DECISION_FIELD_NAMES?.has("attachment"), false);
    assert.equal(added.DECISION_FIELD_REASONS?.has("too_many_words"), false);
  });

  it("the refusal is read from the data, or not at all", () => {
    const parse = added.parseDecisionFieldRefusal;
    assert.ok(parse, "parseDecisionFieldRefusal is exported");
    const data = {
      kind: "decision_field_invalid",
      field: { name: "answer", question_id: "region" },
      reason: "unknown_choice",
    };
    assert.deepEqual(parse(data), { field: "answer", questionId: "region", reason: "unknown_choice" });
    assert.deepEqual(parse({ ...data, field: { name: "approver_id" }, reason: "required" }), {
      field: "approver_id",
      questionId: null,
      reason: "required",
    });
    // Another kind, and data that is no object.
    assert.equal(parse({ ...data, kind: "decision_refused" }), null);
    for (const other of [undefined, null, "decision_field_invalid", [data], 7]) {
      assert.equal(parse(other), null);
    }
  });

  it("every other refusal of a decide names no field", async () => {
    const others: Array<Record<string, unknown>> = [
      // Invalid params that name no field: an id that is not pending.
      { code: -32602, message: "gating decision failed" },
      // The decision's own refusal: a set that is no longer open.
      {
        code: -32602,
        message: `decision ${pendingId} refused the input: not_open`,
        data: { kind: "decision_refused", decision_refusal: { kind: "not_open" } },
      },
      {
        code: -32602,
        message: `decision ${pendingId} refused the input: expired`,
        data: { kind: "decision_refused", decision_refusal: { kind: "expired" } },
      },
      // The kind on another code is not this refusal.
      {
        code: -32603,
        message: "internal",
        data: { kind: "decision_field_invalid", field: { name: "answers" } },
      },
      // Nor is it with a field and a rule this SDK lists: a field is read
      // under invalid params alone.
      {
        code: -32603,
        message: "internal",
        data: {
          kind: "decision_field_invalid",
          field: { name: "answer", question_id: "region" },
          reason: "unknown_choice",
        },
      },
      // A listed field and rule under another kind name no field.
      {
        code: -32602,
        message: `decision ${pendingId} refused the input: not_open`,
        data: {
          kind: "decision_refused",
          decision_refusal: { kind: "not_open" },
          field: { name: "answer", question_id: "region" },
          reason: "unknown_choice",
        },
      },
      // A candidate launch refuses the decide whole.
      {
        code: -32047,
        message: "meta/gating/decide is refused: this gateway is a candidate launch",
        data: { kind: "candidate_launch" },
      },
    ];
    for (const payload of others) {
      const error = await rejection({ error: payload });
      assert.ok(error instanceof RpcError, String(error));
      assert.equal((error as Error).name === "DecisionFieldInvalidError", false, String(payload.message));
      assert.equal(error.code, payload.code);
      assert.deepEqual(error.data ?? null, payload.data ?? null);
    }
  });

  it("the corrected answer goes to the same request", async () => {
    const { handle, sent } = await scriptedHandle([
      refused({ name: "answer", question_id: "region" }, "unknown_choice"),
      { result: answeredWire },
    ]);
    const answers: GatingQuestionAnswer[] = [
      { questionId: "region", answer: { kind: "choice", choiceId: "mars" } },
      { questionId: "start", answer: { kind: "free_text", text: "After the freeze" } },
    ];
    const error = typed(
      await handle
        .gatingAnswer(pendingId, { approverId: "desk", presentedDigest: digest, answers })
        .then(
          () => assert.fail("the answer was refused"),
          (refusal: unknown) => refusal,
        ),
    );
    // The refusal names the answer to correct; the other answer stands.
    assert.deepEqual([error.field, error.questionId], ["answer", "region"]);
    const corrected: GatingQuestionAnswer[] = answers.map((answer) =>
      answer.questionId === error.questionId
        ? { questionId: "region", answer: { kind: "choice", choiceId: "eu" } }
        : answer,
    );
    const result = await handle.gatingAnswer(pendingId, {
      approverId: "desk",
      presentedDigest: digest,
      answers: corrected,
    });
    assert.equal(result.outcome, "answered");
    assert.deepEqual(
      sent.map(({ method, params }) => [method, params.pending_id, params.presented_digest]),
      [
        ["meta/gating/decide", pendingId, digest],
        ["meta/gating/decide", pendingId, digest],
      ],
    );
    assert.deepEqual(
      sent.map(({ params }) => params.answers),
      [
        [
          { question_id: "region", answer: { kind: "choice", choice_id: "mars" } },
          { question_id: "start", answer: { kind: "free_text", text: "After the freeze" } },
        ],
        [
          { question_id: "region", answer: { kind: "choice", choice_id: "eu" } },
          { question_id: "start", answer: { kind: "free_text", text: "After the freeze" } },
        ],
      ],
    );
  });

  it("an acknowledgement raises the same typed refusal", async () => {
    const { handle, sent } = await scriptedHandle([
      refused({ name: "presented_digest" }, "malformed", "Invalid params: invalid presented_digest"),
    ]);
    const error = typed(
      await handle.gatingAcknowledge(pendingId, { approverId: "desk", presentedDigest: "abc" }).then(
        () => assert.fail("the acknowledgement was refused"),
        (refusal: unknown) => refusal,
      ),
    );
    assert.deepEqual([error.field, error.questionId, error.reason], ["presented_digest", null, "malformed"]);
    assert.equal(sent.length, 1);
  });
});
