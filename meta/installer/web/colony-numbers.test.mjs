import assert from "node:assert/strict";
import test from "node:test";
import { excerptNumbers, readerNumbers } from "./colony-numbers.mjs";

const line = { id: "007", original: "  北 🦊\t+003.10, -2, -2  ", numbers: ["+003.10", "-2", "-2"] };
const skipped = { id: "1000", original: "none", numbers: [] };
const last = { id: "007", original: "zero -0 and 0012", numbers: ["-0", "0012"] };
const lines = [line, skipped, last];
const reader = JSON.stringify({ lines, gaps: [] });
const paste = lines.map(({ id, original }) => id + "\t" + original).join("\n");

function rejected(value) {
  assert.equal(typeof value?.error, "string");
  assert.ok(value.error.trim());
  assert.ok(!("report" in value));
}

test("pasted and reader lines preserve exact IDs, originals, order and duplicate signed values", () => {
  const expected = { report: { structured: true, rows: 5, totals: [], table: [
    ["ID", "Original", "Value"],
    ["007", line.original, 3.1], ["007", line.original, -2], ["007", line.original, -2],
    ["007", last.original, 0], ["007", last.original, 12],
  ] } };
  for (const text of [paste, paste + "\n", paste.replaceAll("\n", "\r\n") + "\r\n"]) {
    assert.deepEqual(excerptNumbers(text), expected);
  }
  for (const text of [reader, "\n```json\r\n" + reader + "\r\n```", "```\n" + reader + "\n```",
    reader.replace("北", "\\u5317"), JSON.stringify({ gaps: [], lines }, null, 2)]) {
    assert.deepEqual(readerNumbers(text), expected);
  }
});

test("only original ASCII signed decimal matches count, even in dates or punctuation", () => {
  const original = "2026-07-01, 1,234, 9.";
  const { report } = excerptNumbers(" 001 \t" + original);
  assert.deepEqual(report.table.slice(1), [2026, -7, -1, 1, 234, 9].map(n => [" 001 ", original, n]));
  for (const value of ["−10", "− 9", "－2", ".5", "-.5", "1e3", "1.5E-2", "١٢٣", "２"]) {
    rejected(excerptNumbers("id\t10 then " + value));
    rejected(readerNumbers(JSON.stringify({ lines: [{ id: "id", original: value, numbers: ["5"] }], gaps: [] })));
  }
  rejected(excerptNumbers("1234\tnone\n"));
  rejected(readerNumbers(JSON.stringify({ lines: [skipped], gaps: [] })));
});

test("decimals normalize exactly without rounding overprecise inputs into supported values", () => {
  const original = "+000.000001000 -000123456789.12345600 999999999999999 0.00000000000";
  const { report } = excerptNumbers("id\t" + original);
  assert.deepEqual(report.table.slice(1).map(row => row[2]), [0.000001, -123456789.123456, 999999999999999, 0]);
  for (const token of ["0.0000001", "0.10000000000000001", "1234567890.123456", "999999999999999.01",
    "-1000000000000000", "9007199254740993", "9".repeat(4096)]) {
    rejected(excerptNumbers(paste + "\nid\t" + token));
    rejected(readerNumbers(JSON.stringify({ lines: [line, { id: "a", original: token, numbers: [token] }], gaps: [] })));
  }
});

test("each reader token must be an exact string, with no added, missing or reordered tokens", () => {
  for (const numbers of [[3.1, -2, -2], ["+003.10", -2, -2], ["003.10", "-2", "-2"],
    ["+3.1", "-2", "-2"], ["+003.10", "-2"], ["-2", "+003.10", "-2"], [...line.numbers, "7"], []]) {
    rejected(readerNumbers(JSON.stringify({ lines: [last, { ...line, numbers }], gaps: [] })));
  }
  rejected(readerNumbers(JSON.stringify({ lines: [last, { ...skipped, numbers: ["1000"] }], gaps: [] })));
});

test("unrelated replies are ineligible and malformed reader tables never yield a partial report", () => {
  for (const text of [null, "", "lines 1 to 5", "{}", "[]", '{"headers":["lines"],"rows":[[1]]}', "a".repeat(524289)]) {
    assert.equal(readerNumbers(text), null);
  }
  for (const text of [reader.slice(0, -1), reader + " additional text", "```json\n" + reader, '{"lines":[]}', '{"gaps":[]}',
    '{"lines":[],"gaps":[]}', reader.replace('"lines":', '"lines":[],"lines":'),
    reader.replace('"id":', '"\\u0069d":"ignored","id":'), reader.replace('"gaps":[]', '"gaps":["missing"]'),
    JSON.stringify({ lines, gaps: [], extra: true }), JSON.stringify({ lines: line, gaps: [] }),
    JSON.stringify({ lines, gaps: null })]) rejected(readerNumbers(text));
  for (const invalid of [null, [], {}, { ...line, extra: 1 }, { ...line, id: 7 }, { ...line, id: " " },
    { ...line, numbers: null }, { ...line, original: 123 }, { ...line, original: line.original + "\n" },
    { ...line, id: "a\rb" }, { ...skipped, original: "\ud800" }]) {
    rejected(readerNumbers(JSON.stringify({ lines: [last, invalid], gaps: [] })));
  }
});

test("malformed pasted records are rejected even after valid lines", () => {
  for (const text of [null, "", "no separator", "\t1", "  \t1", paste + "\n\n", paste + "\nno ID",
    "A\t1\rB\t2", paste + "\r", "id\t1\n\nid\t2", "id\t1\x00", "id\t1\ud800",
    "a".repeat(4097) + "\t1", "id\t" + "a".repeat(4096) + "1"]) rejected(excerptNumbers(text));
});

test("bounds both incoming UTF-8 bytes and expansion, including repeated original text", () => {
  assert.equal(excerptNumbers("id\t1\n".repeat(1000)).report.rows, 1000);
  rejected(excerptNumbers("id\t1\n".repeat(1001)));
  rejected(excerptNumbers("id\t" + "1 ".repeat(1000)));
  rejected(excerptNumbers("id\t" + "🦊".repeat(1000) + " 1".repeat(140)));
  const large = "界".repeat(4000);
  rejected(excerptNumbers(("id\t" + large + "\n").repeat(44) + "id\t1"));
  rejected(readerNumbers(JSON.stringify({ lines: [line, ...Array(44).fill({ ...skipped, original: large })], gaps: [] })));
});

test("direct preview recognizes a complete extract while the writer check flags partial input", () => {
  const direct = { direct: true };
  for (const reply of ['{"lines":["unrelated"]}', '{"gaps":[]}']) {
    assert.equal(readerNumbers(reply, direct), null);
    rejected(readerNumbers(reply));
  }
  assert.deepEqual(readerNumbers(reader, direct), excerptNumbers(paste));
  rejected(readerNumbers(JSON.stringify({ lines, gaps: ["partial"] }), direct));
  rejected(readerNumbers(JSON.stringify({ lines: [{ ...line, numbers: ["-2"] }], gaps: [] }), direct));
});
