import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";
import { workbook, workbookTable } from "./xlsx.mjs";

const sales = {
  headers: ["Region", "Units"],
  rows: [["North", 42], ["South", 37], ["Central", 81]],
  sum_columns: ["Units"],
};
const mixed = {
  headers: ["Name", "Notes", "OK", "Value"],
  rows: [["Zürich 🦦", "<>&\r\n_x0041_", true, -0.2], ["001", "=SUM(D2:D3)", false, null]],
};

test("browser and standalone writers preserve the original workbook bytes", () => {
  // SHA-256 of each complete report from the original Node Buffer/zlib writer.
  for (const [args, digest] of [
    [sales, "320e7331b00519911b331ef1a87afe9583ecfa991599bcbac3abfec85cc6be2b"],
    [mixed, "fce902134af28d669f859066b7c46322fb0cbd35b8df8fa1934818bb276a4723"],
  ]) {
    const { table } = workbookTable(args);
    const bytes = workbook(table, "Report");
    assert.equal(bytes.constructor, Uint8Array);
    assert.equal(createHash("sha256").update(bytes).digest("hex"), digest);
  }
});

test("formula-like text, leading zeroes, XML and OOXML escapes stay literal", () => {
  const xml = new TextDecoder().decode(workbook(workbookTable(mixed).table, "Report"));
  assert.match(xml, /<c r="B3" t="inlineStr"><is><t xml:space="preserve">=SUM\(D2:D3\)<\/t>/);
  assert.match(xml, />001<\/t>/);
  assert.match(xml, /&lt;&gt;&amp;&#13;\n_x005F_x0041_/);
  assert.match(xml, /Zürich 🦦/);
  assert.doesNotMatch(xml, /<f[ >]/);
});

test("decimal totals preserve column order and leave the input unchanged", () => {
  const headers = ["Count", "Code", "Amount"];
  const rows = [[2, "007", 0.1], [-3, "008", 0.2]];
  const args = { headers, rows, sum_columns: ["Amount", "Count"] };
  const before = structuredClone(args);
  assert.deepEqual(workbookTable(args), {
    table: [headers, ...rows, [-1, null, 0.3]],
    totals: [{ column: "Amount", value: 0.3 }, { column: "Count", value: -1 }],
  });
  assert.deepEqual(args, before);
  assert.deepEqual(workbookTable({ headers, rows }), { table: [headers, ...rows], totals: [] });
});

test("rejects untrusted shapes, extra fields, invalid headers and nonliteral cells", () => {
  for (const args of [null, false, undefined, [], {}, "{}", { ...sales, path: "other.xlsx" },
                      { ...sales, rows: [] }, { ...sales, rows: [null] },
                      { ...sales, rows: [["North"]] }, { ...sales, rows: [["North", 1, 2]] },
                      { ...sales, headers: ["Units", "Units"] },
                      { ...sales, sum_columns: ["Units", "Units"] },
                      { ...sales, sum_columns: "Units" }, { ...sales, sum_columns: ["Other"] },
                      { ...sales, sum_columns: ["Region"] }]) {
    assert.equal(workbookTable(args), null);
  }
  for (const header of ["", " \t", "x".repeat(129), "\ud800", null, 1]) {
    assert.equal(workbookTable({ headers: [header], rows: [[1]] }), null);
  }
  for (const value of [{}, [], undefined, "\0", "\ufffe", "\uffff", "\ud800", "\udfff", "🦦".repeat(2049),
                       NaN, Infinity, 1e-7, -1e15, 1234567890.123456]) {
    assert.equal(workbookTable({ headers: ["Item"], rows: [[value]] }), null);
  }
  assert.equal(workbookTable({ ...sales, rows: [["North", 999999999999999], ["South", 1]] }), null);
});

test("enforces Excel dimensions, UTF-16 cell lengths and the UTF-8 JSON budget", () => {
  const column = { headers: ["Source"], rows: [["🦦".repeat(2048)]] };
  assert.ok(workbookTable(column));
  assert.ok(workbookTable({ ...column, rows: Array(1000).fill([""]) }));
  assert.equal(workbookTable({ ...column, rows: Array(1001).fill([""]) }), null);
  assert.equal(workbookTable({ ...column, rows: Array(64).fill(column.rows[0]) }), null);
  const headers = Array.from({ length: 27 }, (_, i) => String(i));
  assert.equal(workbookTable({ headers, rows: [headers] }), null);
  assert.ok(workbookTable({ headers: headers.slice(1), rows: [headers.slice(1)] }));
});

test("the checked standalone source still parses as one concatenated module", () => {
  const read = name => readFileSync(new URL(name, import.meta.url), "utf8");
  const input = [
    "const tool = " + read("tool.json") + ";",
    read("xlsx.mjs"), read("save.mjs"), read("verify-source.mjs"),
    "invoke.checkSource = args => prepareSource(args, process.argv[3], process.argv[4]);",
    read("stdio.mjs"),
  ].join("\n");
  const result = spawnSync(process.execPath, ["--input-type=module", "--check"], { input, encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
});
