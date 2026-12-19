import assert from "node:assert/strict";
import test from "node:test";
import { reviewWorkbook, workbookSourceText } from "./colony-workbook.mjs";

test("workbook review preserves exact numeric values and literal strings", () => {
  const table = '{"headers": ["Source", "Count"], "rows":[["001",1.20],["=2+2",0.1]],"sum_columns":["Count"]}';
  for (const text of [table, "\n```json\n" + table + "\n```", table.replace("001","\\u003001")]) {
    const result = reviewWorkbook(text);
    assert.ok(result.structured);
    assert.equal(result.rows, 2);
    assert.deepEqual(result.table, [["Source","Count"],["001",1.2],["=2+2",0.1],[null,1.3]]);
  }
});

test("duplicate fields, unsafe numbers and mixed prose keep the original reply as text", () => {
  for (const source of ['{"headers":["A"],"headers":["B"],"rows":[[2]]}',
    '{"headers":["A"],"rows":[[0.10000000000000001]]}',
    '{"headers":["A"],"rows":[[9007199254740993]]}',
    '{"headers":["A"],"rows":[[1e-400]]}', '{"headers":["A"],"rows":[["012"]],"sum_columns":["A"]}',
    '{"headers":["A"],"rows":[[1]]}\n\nPartial result only.', "A\nB\nB\n", "+1\n@name\n0012"]) {
    const result = reviewWorkbook(source);
    assert.equal(result.structured, false);
    assert.deepEqual(result.table, [["Source"], ...source.split("\n").map(line => [line])]);
  }
});

test("workbook review refuses oversized results without dropping rows or cell content", () => {
  for (const text of ["a\n".repeat(1000), "a".repeat(4097), "bad\x00text", "a\ud800", " \t ",
    ("é".repeat(500) + "\n").repeat(600)]) assert.equal(reviewWorkbook(text), null);
});

function reviewTable(headers, rows, sum_columns = []) {
  return reviewWorkbook(JSON.stringify({ headers, rows, sum_columns }));
}

// Mirror the literal source fixtures in Connect's verify-source.test.mjs.
test("source text preserves exact whitespace, duplicates, Unicode and final empty rows", () => {
  const rows = [[" É 🦊\t"], [""], [" É 🦊\t"], [""]];
  assert.equal(workbookSourceText(reviewTable(["Source"], rows)), " É 🦊\t\n\n É 🦊\t\n");
  assert.equal(workbookSourceText(reviewTable(["Source"], [[""]])), "");
  assert.equal(workbookSourceText(reviewTable(["Source"], [[""], ["abc"], ["abc"]])), "\nabc\nabc");
  assert.equal(workbookSourceText(reviewTable(["heading", "Source"], [["ignored", "e\u0301"]])), "e\u0301");
});

test("one repeated Heading precedes Source lines and the computed total is excluded", () => {
  const heading = "\ufeffBoard:";
  const rows = [[10, heading, "  Zürich 🦊\t"], [2, heading, "001"], [0, heading, ""]];
  const report = reviewTable(["Value", "Heading", "Source"], rows, ["Value"]);
  assert.deepEqual(report.table.at(-1), [12, null, null]);
  assert.equal(workbookSourceText(report), "\ufeffBoard:\n  Zürich 🦊\t\n001\n");
  assert.deepEqual(report.table.at(-1), [12, null, null]);
  assert.equal(workbookSourceText(reviewTable(["Source", "Heading"], [["abc", ""]])), "\nabc");
});

test("rejects implicit, ambiguous or malformed source columns and inconsistent headings", () => {
  for (const report of [null, undefined, {}, reviewWorkbook("abc\n"), reviewWorkbook('{"rows":[]}'),
    reviewTable(["source"], [["abc"]]), reviewTable([" Source"], [["abc"]]),
    reviewTable(["Source", "Source"], [["abc", "abc"]]),
    reviewTable(["Source", "Other\nheader"], [["abc", 1]]),
    reviewTable(["Heading", "Source"], [["Title", "a"], ["Title ", "b"]]),
    { ...reviewTable(["Source"], [["a"], ["b"]]), rows: 1 },
    { ...reviewTable(["Source"], [["a"]]), table: [["Source"], ["a", "b"]] }]) {
    assert.equal(workbookSourceText(report), null);
  }
  for (const value of [null, 123, true, ["abc"], {}, "a\nb", "a\rb", "a\r\nb", "\ud800", "\udfff"]) {
    assert.equal(workbookSourceText(reviewTable(["Source"], [[value]])), null);
    assert.equal(workbookSourceText(reviewTable(["Source", "Heading"], [["abc", value]])), null);
  }
});
