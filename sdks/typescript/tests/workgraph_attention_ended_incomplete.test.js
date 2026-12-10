/**
 * The goal status read's ended-incomplete vocabulary in the TypeScript SDK.
 *
 * `record`, `verdict`, a receipt's `reconciled_from` and a pass decision's
 * `kind` are vocabularies that may grow; `ended_incomplete` is a value of
 * each. A row carries the marker of unknown effects and the marked revision,
 * and a receipt the acknowledged start's count. A value a later host adds to
 * a vocabulary is kept as it came; a member of the wrong type is refused as
 * an invalid response.
 */

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { MeerkatError } from "../dist/index.js";
import {
  parseAttentionStartPassDecision,
  parseAttentionWeighingView,
} from "../dist/generated/types.js";

/** An ended-incomplete row whose item moved, writer not known. */
function row(changes = {}) {
  return {
    ledger: "row",
    record: "ended_incomplete",
    starts: 1,
    item_revision: 4,
    started_claimed_at_utc_ms: 0,
    incomplete_end_starts: 1,
    marked_item_revision: 0,
    marked_by: { writer: "not_marked" },
    started_over_record: "no_record",
    started_over_item_revision: 0,
    row_revision: 3,
    evidence: "carried",
    verdict: "ended_incomplete",
    reconciliations: [
      {
        item_revision: 4,
        starts: 1,
        reconciled_from: "ended_incomplete",
        acknowledged_incomplete_end_starts: 1,
        kept_marked_item_revision: 0,
        principal: "operator",
        reason: "seen by the operator",
        at: "2026-11-29T12:00:00Z",
      },
    ],
    ...changes,
  };
}

function refused(run) {
  assert.throws(
    run,
    (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
  );
}

describe("the goal status read's ended-incomplete record", () => {
  it("carries the record, the verdict, the marker, the mark and the acknowledgment", () => {
    const parsed = parseAttentionWeighingView(row());
    assert.equal(parsed.record, "ended_incomplete");
    assert.equal(parsed.verdict, "ended_incomplete");
    assert.equal(parsed.incomplete_end_starts, 1);
    assert.equal(parsed.marked_item_revision, 0);
    assert.equal(parsed.reconciliations[0].reconciled_from, "ended_incomplete");
    assert.equal(parsed.reconciliations[0].acknowledged_incomplete_end_starts, 1);
    assert.equal(parsed.reconciliations[0].kept_marked_item_revision, 0);
    assert.equal(parsed.reconciliations[0].at, "2026-11-29T12:00:00Z");
    assert.deepEqual(parseAttentionStartPassDecision({ kind: "ended_incomplete" }), {
      kind: "ended_incomplete",
    });
  });

  it("names the writer of a marked write", () => {
    assert.deepEqual(parseAttentionWeighingView(row()).marked_by, { writer: "not_marked" });
    const member = { writer: "member", owner: { kind: "agent", id: "another-member" } };
    assert.equal(
      parseAttentionWeighingView(row({ marked_item_revision: 5, marked_by: member })).marked_by
        .writer,
      "member",
    );
    const operator = { writer: "host_operator", principal: "operator-b" };
    assert.deepEqual(
      parseAttentionWeighingView(row({ marked_item_revision: 5, marked_by: operator })).marked_by,
      operator,
    );
    // A writer a later host names is kept as it came.
    const later = { writer: "somebody", name: "x" };
    assert.deepEqual(parseAttentionWeighingView(row({ marked_by: later })).marked_by, later);
    assert.equal(
      parseAttentionWeighingView({ ledger: "earlier_ledger_version", version: 1 }).ledger,
      "earlier_ledger_version",
    );
  });

  it("reads a commit that is not known as a pass decision of its own", () => {
    const decision = parseAttentionStartPassDecision({ kind: "commit_not_known" });
    assert.deepEqual(decision, { kind: "commit_not_known" });
    assert.notDeepEqual(decision, parseAttentionStartPassDecision({ kind: "store_error" }));
  });

  it("keeps a value a later host adds and refuses a member of the wrong type", () => {
    for (const member of ["record", "verdict"]) {
      const parsed = parseAttentionWeighingView(row({ [member]: "ended_somehow" }));
      assert.equal(parsed[member], "ended_somehow");
      assert.equal(parsed.incomplete_end_starts, 1);
    }
    const later = { kind: "ended_somehow", detail: 1 };
    assert.deepEqual(parseAttentionStartPassDecision(later), later);
    refused(() => parseAttentionWeighingView(row({ incomplete_end_starts: "one" })));
    refused(() => parseAttentionStartPassDecision({ detail: 1 }));
  });
});
