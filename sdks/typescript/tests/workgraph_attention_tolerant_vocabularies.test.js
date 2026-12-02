/**
 * The goal status read keeps what a later host adds, in the TypeScript SDK.
 *
 * The four attention members of `workgraph/goal/status` are status values on
 * a read. Their vocabularies may grow: a later host can send a word or a tag
 * this SDK does not know. Such a value is kept as it came and never fails
 * the answer; the members beside it are read as before. What is not a
 * vocabulary stays fail-closed: a mistyped member, a missing tag and a tag
 * that is not a string are refused as an invalid response.
 */

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { MeerkatError } from "../dist/index.js";
import { parseGoalStatusResult } from "../dist/generated/types.js";

const TIMESTAMP = "2026-05-12T12:00:00Z";

function item() {
  return {
    id: "prep-dentist-ride",
    realm_id: "example",
    namespace: "team/appointments",
    title: "Prep A for non-preferred dentist car",
    status: "open",
    priority: "high",
    completion_policy: { kind: "self_attest" },
    cancelled_child_join_policy: "require_success",
    failed_child_join_policy: "require_success",
    labels: [],
    revision: 1,
    machine_state: {},
    created_at: TIMESTAMP,
    updated_at: TIMESTAMP,
    external_refs: [],
    evidence_refs: [],
  };
}

function attention() {
  return {
    binding_id: "attn-1",
    work_ref: {
      realm_id: "example",
      namespace: "team/appointments",
      item_id: "prep-dentist-ride",
    },
    target: { kind: "session", session_id: "019e63c2-0000-7000-8000-000000000030" },
    mode: "pursue",
    status: { state: "active" },
    delegated_authority: "request_closure",
    created_at: TIMESTAMP,
    updated_at: TIMESTAMP,
  };
}

function receipt(changes = {}) {
  return {
    item_revision: 4,
    starts: 1,
    reconciled_from: "started",
    acknowledged_incomplete_end_starts: 0,
    kept_marked_item_revision: 0,
    principal: "operator",
    reason: "seen by the operator",
    at: "2026-11-29T12:00:00Z",
    ...changes,
  };
}

function row(changes = {}) {
  return {
    ledger: "row",
    record: "weighed",
    starts: 2,
    item_revision: 4,
    started_claimed_at_utc_ms: 0,
    incomplete_end_starts: 0,
    marked_item_revision: 0,
    marked_by: { writer: "not_marked" },
    started_over_record: "no_record",
    started_over_item_revision: 0,
    row_revision: 3,
    evidence: "carried",
    verdict: "up_to_date",
    reconciliations: [receipt()],
    ...changes,
  };
}

function continuity(changes = {}) {
  return {
    continuity: "read",
    ledger_epoch: 1,
    ledger_starts: 2,
    ledger_resolutions: 2,
    enrolled: true,
    witness: { witness: "held", names_ledger: true, epoch: 1, starts: 2, resolutions: 2 },
    verdict: "carried",
    ...changes,
  };
}

function answer(members = {}) {
  return {
    item: item(),
    attention: attention(),
    attention_turn_starts: "opted_in",
    attention_weighing: row(),
    attention_continuity: continuity(),
    attention_start_pass: { pass: "unanswered" },
    ...members,
  };
}

function refused(run) {
  assert.throws(
    run,
    (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
  );
}

describe("the goal status read's growing vocabularies", () => {
  it("reads an answer this SDK knows whole", () => {
    const status = parseGoalStatusResult(answer());
    assert.equal(status.item.id, "prep-dentist-ride");
    assert.equal(status.attention.binding_id, "attn-1");
    assert.equal(status.attention_turn_starts, "opted_in");
    assert.equal(status.attention_weighing.record, "weighed");
    assert.equal(status.attention_continuity.verdict, "carried");
    assert.deepEqual(status.attention_start_pass, { pass: "unanswered" });
  });

  it("keeps a word a later host adds and reads the answer", () => {
    // One unknown word in every string vocabulary of the four members.
    const status = parseGoalStatusResult(
      answer({
        attention_turn_starts: "later_switch_answer",
        attention_weighing: row({
          record: "later_record",
          verdict: "later_verdict",
          evidence: "later_evidence",
          started_over_record: "later_record",
          reconciliations: [receipt({ reconciled_from: "later_record" })],
        }),
        attention_continuity: continuity({ verdict: "later_continuity_verdict" }),
        attention_start_pass: { pass: "not_run", reason: "later_reason" },
      }),
    );
    assert.equal(status.attention_turn_starts, "later_switch_answer");
    const weighing = status.attention_weighing;
    assert.equal(weighing.record, "later_record");
    assert.equal(weighing.verdict, "later_verdict");
    assert.equal(weighing.evidence, "later_evidence");
    assert.equal(weighing.started_over_record, "later_record");
    assert.equal(weighing.reconciliations[0].reconciled_from, "later_record");
    assert.equal(status.attention_continuity.verdict, "later_continuity_verdict");
    assert.deepEqual(status.attention_start_pass, { pass: "not_run", reason: "later_reason" });
    // The known members beside them are read as before.
    assert.equal(status.item.id, "prep-dentist-ride");
    assert.equal(status.attention.binding_id, "attn-1");
    assert.equal(weighing.ledger, "row");
    assert.equal(weighing.starts, 2);
    assert.equal(weighing.reconciliations[0].principal, "operator");
    assert.equal(status.attention_continuity.ledger_starts, 2);
    assert.equal(status.attention_continuity.witness.witness, "held");
  });

  it("keeps a tag a later host adds as it came and reads the answer", () => {
    // One unknown tag in every tagged union of the four members.
    const laterLedger = { ledger: "later_ledger", detail: { n: 1 } };
    const laterContinuity = { continuity: "later_continuity", epoch: 7 };
    const laterPass = { pass: "later_pass", pass_id: "p-9" };
    const outer = parseGoalStatusResult(
      answer({
        attention_weighing: laterLedger,
        attention_continuity: laterContinuity,
        attention_start_pass: laterPass,
      }),
    );
    assert.deepEqual(outer.attention_weighing, laterLedger);
    assert.deepEqual(outer.attention_continuity, laterContinuity);
    assert.deepEqual(outer.attention_start_pass, laterPass);
    assert.equal(outer.item.id, "prep-dentist-ride");
    assert.equal(outer.attention_turn_starts, "opted_in");

    // A later tag inside a variant this SDK knows: the variant is read and
    // the inner value is kept as it came.
    const laterWriter = { writer: "later_writer", name: "somebody" };
    const laterWitness = { witness: "later_witness", place: "elsewhere" };
    const laterDecision = { kind: "later_kind", detail: "x" };
    const inner = parseGoalStatusResult(
      answer({
        attention_weighing: row({ marked_item_revision: 5, marked_by: laterWriter }),
        attention_continuity: continuity({ witness: laterWitness }),
        attention_start_pass: {
          pass: "complete",
          pass_id: "p-1",
          started_at: TIMESTAMP,
          ended_at: TIMESTAMP,
          decision: laterDecision,
        },
      }),
    );
    assert.deepEqual(inner.attention_weighing.marked_by, laterWriter);
    assert.equal(inner.attention_weighing.marked_item_revision, 5);
    assert.equal(inner.attention_weighing.record, "weighed");
    assert.deepEqual(inner.attention_continuity.witness, laterWitness);
    assert.equal(inner.attention_continuity.verdict, "carried");
    assert.deepEqual(inner.attention_start_pass.decision, laterDecision);
    assert.equal(inner.attention_start_pass.pass_id, "p-1");
  });

  it("still refuses what is not a vocabulary", () => {
    // A member of a known variant with the wrong type.
    refused(() =>
      parseGoalStatusResult(answer({ attention_weighing: row({ incomplete_end_starts: "one" }) })),
    );
    // A word that is not a string.
    refused(() => parseGoalStatusResult(answer({ attention_weighing: row({ record: 7 }) })));
    refused(() => parseGoalStatusResult(answer({ attention_turn_starts: 7 })));
    // A union without its tag, and with a tag that is not a string.
    refused(() => parseGoalStatusResult(answer({ attention_weighing: { detail: 1 } })));
    refused(() => parseGoalStatusResult(answer({ attention_start_pass: { pass: 7 } })));
    refused(() =>
      parseGoalStatusResult(
        answer({ attention_continuity: continuity({ witness: { names_ledger: true } }) }),
      ),
    );
    // A known variant that lacks a member it requires.
    refused(() => parseGoalStatusResult(answer({ attention_start_pass: { pass: "in_progress" } })));
  });
});
