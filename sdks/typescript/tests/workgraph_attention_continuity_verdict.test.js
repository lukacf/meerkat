/**
 * The goal status read's continuity verdict in the TypeScript SDK.
 *
 * `attention_continuity.verdict` is a vocabulary of three values that may
 * grow. The third, `announcement_outstanding`, is the witness's own word: it
 * was told of a resolution it has not counted yet, so the answer is not
 * settled (read again). It is a value of its own beside `not_carried`. A word
 * a later host adds is kept as it came and is none of the three; a verdict
 * that is not a string is refused as an invalid response.
 */

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { MeerkatError } from "../dist/index.js";
import { parseAttentionContinuityView } from "../dist/generated/types.js";

/** A `read` continuity answer, as a host sends it in that moment. */
function read(verdict) {
  return {
    continuity: "read",
    ledger_epoch: 1,
    ledger_starts: 1,
    ledger_resolutions: 1,
    enrolled: true,
    witness: {
      witness: "held",
      names_ledger: false,
      epoch: 0,
      starts: 0,
      resolutions: 0,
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

  it("keeps a word a later host adds and refuses a verdict that is not a string", () => {
    const parsed = parseAttentionContinuityView(read("settling"));
    assert.equal(parsed.verdict, "settling");
    assert.equal(
      ["carried", "not_carried", "announcement_outstanding"].includes(parsed.verdict),
      false,
    );
    assert.equal(parsed.ledger_starts, 1);
    assert.throws(
      () => parseAttentionContinuityView(read(7)),
      (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });
});
