import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { matchesSource } from "./verify-source.mjs";

const pin = text => createHash("sha256").update(text).digest("hex");
const table = { headers: ["Source"], rows: [["abc"]] };
const digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

test("requires an exact operator pin", () => {
  assert.equal(matchesSource(table, digest), true);
  for (const invalid of [undefined, null, false, 0, "", [digest], digest.toUpperCase(),
                         digest.slice(1), digest + "\n", "g".repeat(64), "0".repeat(64)]) {
    assert.equal(matchesSource({ ...table, digest }, invalid), false);
  }
});

test("preserves blank lines, duplicates, whitespace, Unicode and a final LF", () => {
  const rows = [[" É 🦊\t"], [""], [" É 🦊\t"], [""]];
  const text = " É 🦊\t\n\n É 🦊\t\n";
  assert.equal(matchesSource({ ...table, rows }, pin(text)), true);
  for (const changed of [text.normalize("NFD"), text.slice(1), text.slice(0, -1),
                         text.replaceAll("\n", "\r\n"), text.replace("\n\n", "\n")]) {
    assert.equal(matchesSource({ ...table, rows }, pin(changed)), false);
  }
});

test("uses one repeated heading and the exact source order regardless of column order", () => {
  const headers = ["Value", "Heading", "Source"];
  const rows = [[1, "Board:", "- A"], [2, "Board:", "- B"]];
  const expected = pin("Board:\n- A\n- B");
  assert.equal(matchesSource({ headers, rows }, expected), true);
  assert.equal(matchesSource({ headers, rows: rows.toReversed() }, expected), false);
  assert.equal(matchesSource({ headers, rows }, pin("Board:\n- A\nBoard:\n- B")), false);
  for (const second of ["Board", "", null, ["Board:"]]) {
    assert.equal(matchesSource({ headers, rows: [rows[0], [2, second, "- B"]] }, expected), false);
  }
});

test("rejects invalid cells even when joining or UTF-8 conversion would match", () => {
  for (const value of [null, 123, true, ["abc"], {}, "a\nb", "a\rb", "a\r\nb", "\ud800", "\udfff"]) {
    assert.equal(matchesSource({ ...table, rows: [[value]] }, pin([value].join(""))), false);
    assert.equal(matchesSource({ headers: ["Source", "Heading"], rows: [["abc", value]] },
                               pin([value, "abc"].join("\n"))), false);
  }
});

test("rejects missing, malformed and duplicate headers", () => {
  for (const headers of [[], ["source"], [" Source"], ["Heading"], ["Source", "Source"],
                         ["Source", "Heading", "Heading"], ["Source", "Other", "Other"],
                         ...["", " \t", "\ud800", "a\nb", "x".repeat(129), null, 1, ["x"]]
                           .map(value => ["Source", value])]) {
    const rows = [headers.map(name => name === "Heading" ? "Title" : "abc")];
    const expected = headers.includes("Heading") ? pin("Title\nabc") : digest;
    assert.equal(matchesSource({ headers, rows }, expected), false);
  }
});

test("requires a nonempty rectangular table of scalar cells", () => {
  for (const args of [undefined, null, [], {}, { rows: table.rows }, { ...table, headers: "Source" }]) {
    assert.equal(matchesSource(args, digest), false);
  }
  for (const rows of [null, [], [[]], ["abc"], [[["abc"]]], [["abc", 2]], [["abc"], []]]) {
    assert.equal(matchesSource({ ...table, rows }, digest), false);
  }
  for (const extra of [[], {}, undefined]) {
    assert.equal(matchesSource({ headers: ["Source", "Value"], rows: [["abc", extra]] }, digest), false);
  }
});
