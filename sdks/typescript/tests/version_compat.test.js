import assert from "node:assert/strict";
import { it } from "node:test";
import { isCompatibleWith } from "../dist/generated/version_compat.js";

it("compares fully parsed Rust ContractVersion values in either order", () => {
  for (const [left, right, expected] of [
    ["0.9.33", "0.9.35", true],
    ["0.9.35-rc.1", "0.9.33-alpha.1+build.5", true],
    ["0.9.0", "0.10.0", false],
    ["1.2.3", "1.4294967295.4294967295", true],
    ["1.2.3", "2.2.3", false],
    ["+0.009.+35", "0.9.35", true],
    ["0.9." + "0".repeat(5000) + "35", "0.9.35", true],
  ]) {
    assert.equal(isCompatibleWith(left, right), expected, left);
    assert.equal(isCompatibleWith(right, left), expected, right);
  }
});

it("rejects a malformed server or client version before checking compatibility", () => {
  for (const malformed of [
    "0.9",
    "0.9-rc.1",
    "0.9.33.1",
    ".9.33",
    "0.9.",
    "0.9.-1",
    "0.9. 1",
    "0.9.1\n",
    "0.9.1_0",
    "0.9.0x10",
    "0.9.1e3",
    "0.9.١",
    "0.9.4294967296",
    "0.9.1+build",
  ]) {
    assert.equal(isCompatibleWith(malformed, "0.9.35"), false, malformed);
    assert.equal(isCompatibleWith("0.9.35", malformed), false, malformed);
  }
});
