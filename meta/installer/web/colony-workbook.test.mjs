import assert from "node:assert/strict";
import test from "node:test";
import { reviewWorkbook } from "./colony-workbook.mjs";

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
