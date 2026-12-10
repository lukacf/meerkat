/**
 * The goal status read's continuity verdict in the TypeScript SDK.
 *
 * `attention_continuity.verdict` is a vocabulary of four values that may
 * grow. Two close the store until a declared restore, each with its own
 * cause: `not_carried` (the witness does not carry the ledger) and
 * `store_written_past` (the witness carries the ledger and the store was
 * written past it by a writer that knows no ledger). The fourth,
 * `announcement_outstanding`, is the witness's own word: it was told of a
 * resolution it has not counted yet, so the answer is not settled (read
 * again). It is a value of its own beside `not_carried`. A word a later host
 * adds is kept as it came and is none of the four; a verdict that is not a
 * string is refused as an invalid response.
 */

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { MeerkatError } from "../dist/index.js";
import {
  parseAttentionContinuityView,
  parseAttentionStartPassDecision,
} from "../dist/generated/types.js";

/** A `read` continuity answer, as a host sends it in that moment. */
function read(verdict, namesLedger = false) {
  return {
    continuity: "read",
    ledger_epoch: 1,
    ledger_starts: 1,
    ledger_resolutions: 1,
    enrolled: true,
    witness: {
      witness: "held",
      names_ledger: namesLedger,
      epoch: namesLedger ? 1 : 0,
      starts: namesLedger ? 1 : 0,
      resolutions: namesLedger ? 1 : 0,
    },
    verdict,
  };
}

describe("the goal status read's continuity verdict", () => {
  it("holds announcement_outstanding as its own value", () => {
    for (const verdict of ["carried", "not_carried", "announcement_outstanding"]) {
      assert.equal(parseAttentionContinuityView(read(verdict)).verdict, verdict);
    }
  });

  it("holds store_written_past as its own value", () => {
    // The witness still names the ledger: the cause is the store, not the
    // witness, and the answer reads as itself, never as `not_carried`.
    const parsed = parseAttentionContinuityView(read("store_written_past", true));
    assert.equal(parsed.verdict, "store_written_past");
    assert.equal(parsed.witness.names_ledger, true);
  });

  it("reads a store written past the ledger as a pass decision of its own", () => {
    // What a host's start pass records for a binding of such a store: a
    // kind of its own, apart from `continuity_not_carried`.
    const decision = parseAttentionStartPassDecision({ kind: "store_written_past_the_ledger" });
    assert.deepEqual(decision, { kind: "store_written_past_the_ledger" });
    assert.notDeepEqual(
      decision,
      parseAttentionStartPassDecision({ kind: "continuity_not_carried" }),
    );
  });

  it("keeps a word a later host adds and refuses a verdict that is not a string", () => {
    const parsed = parseAttentionContinuityView(read("settling"));
    assert.equal(parsed.verdict, "settling");
    assert.equal(
      ["carried", "not_carried", "store_written_past", "announcement_outstanding"].includes(
        parsed.verdict,
      ),
      false,
    );
    assert.equal(parsed.ledger_starts, 1);
    assert.throws(
      () => parseAttentionContinuityView(read(7)),
      (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });
});
