import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { chmodSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { matchesSource, prepareSource } from "./verify-source.mjs";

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

function sessionFile(t, data) {
  const dir = mkdtempSync(join(realpathSync(tmpdir()), "source-test-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const path = join(dir, "source");
  writeFileSync(path, data, { mode: 0o600 });
  return path;
}

function rejectsUnchanged(args, expected, path) {
  const before = structuredClone(args);
  assert.equal(prepareSource(args, expected, path), false);
  assert.deepEqual(args, before);
}

test("fills only null source and heading cells while retaining UTF-8 and the BOM", t => {
  const text = "\ufeffBoard:\n  Zürich 🦊\t\n001\n";
  const path = sessionFile(t, text);
  const args = { headers: ["Heading", "Value", "Source", "Flag"],
                 rows: [[null, 10, null, true], ["\ufeffBoard:", null, "001", false],
                        [null, "001", null, null]] };
  assert.equal(prepareSource(args, pin(text), path), true);
  assert.deepEqual(args.rows, [["\ufeffBoard:", 10, "  Zürich 🦊\t", true],
                               ["\ufeffBoard:", null, "001", false], ["\ufeffBoard:", "001", "", null]]);
  assert.equal(matchesSource(args, pin(text)), true);
  assert.equal(prepareSource(args, pin(text), path), true);
});

test("without Heading the first line is a Source cell, including empty and duplicate lines", t => {
  const text = "\nabc\nabc";
  const args = { headers: ["Source"], rows: [[null], [null], ["abc"]] };
  assert.equal(prepareSource(args, pin(text), sessionFile(t, text)), true);
  assert.deepEqual(args.rows, [[""], ["abc"], ["abc"]]);
});

test("rejects malformed tables, wrong counts, and changed literal cells without partial fills", t => {
  const text = "Board:\nA\nB";
  const path = sessionFile(t, text);
  const headers = ["Source", "Heading"];
  for (const rows of [[], [[null, null]], [[null, null], [null, null], [null, null]],
                      [[null, null], [null]], [[null, null], ["b", null]], [[null, null], [null, ""]],
                      [[null, null], [null, "Board: "]], [[null, null], [false, null]]]) {
    rejectsUnchanged({ headers, rows }, pin(text), path);
  }
  for (const invalid of [null, {}, { headers: ["Source", "Source"], rows: [[null, null]] },
                         { headers: ["Value"], rows: [[null], [null], [null]] }]) {
    rejectsUnchanged(invalid, pin(text), path);
  }
});

test("checks the pinned file even for a fully literal table", t => {
  const path = sessionFile(t, "abc");
  const alias = path + ".link";
  symlinkSync(path, alias);
  for (const invalid of [null, undefined, path + ".missing", alias, dirname(path)]) {
    rejectsUnchanged(table, digest, invalid);
  }
  chmodSync(path, 0o640);
  rejectsUnchanged(table, digest, path);
  chmodSync(path, 0o600);
  rejectsUnchanged(table, undefined, path);
  writeFileSync(path, "changed");
  rejectsUnchanged(table, digest, path);
});

test("rejects invalid UTF-8, CR, and overlong lines even with their exact byte pins", t => {
  for (const data of [Buffer.from([0xff]), "abc\r", "x".repeat(4097)]) {
    rejectsUnchanged({ headers: ["Source"], rows: [[null]] }, pin(data), sessionFile(t, data));
  }
});

test("bounds the session file at 512 KiB", t => {
  const text = ("x".repeat(4095) + "\n").repeat(128);
  const args = () => ({ headers: ["Source"], rows: Array.from({ length: 129 }, () => [null]) });
  assert.equal(prepareSource(args(), pin(text), sessionFile(t, text)), true);
  rejectsUnchanged(args(), pin(text + "x"), sessionFile(t, text + "x"));
});
