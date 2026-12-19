// Browser-local download of a result the operator has already opened. Share
// the exact cell and total rules with Connect's installed Excel writer.
import { workbook, workbookTable } from "../../../connect/crates/meerkat-connect/examples/workbook/xlsx.mjs";

const maximum = 512 * 1024;

// Keep the JSON structure, key order and number spelling when checking a
// parsed table. JSON.parse alone drops repeated keys and rounds long numbers.
// Normalize only string escapes, whitespace and redundant fractional zeroes.
export function tokens(text) {
  return text.replace(/"(?:[^"\\]|\\.)*"|\s+|-?\d+(?:\.\d+)?(?:[Ee][+-]?\d+)?/g, token => {
    if (token[0] === '"') return JSON.stringify(JSON.parse(token));
    if (!token.trim()) return "";
    if (token.length > 32 || !token.includes(".") || /[Ee]/.test(token)) return token;
    return token.replace(/0+$/, "").replace(/\.$/, "");
  });
}

function structured(text) {
  const raw = text.trim();
  const source = raw.match(/^```(?:json)?[ \t]*\r?\n([\s\S]*)\n```$/i)?.[1] ?? raw;
  if (!source.trimStart().startsWith("{")) return null;
  try {
    const input = JSON.parse(source);
    const result = workbookTable(input);
    if (!result || tokens(source) !== JSON.stringify(input)) return null;
    return { ...result, rows: input.rows.length, structured: true };
  } catch {
    return null;
  }
}

export function reviewWorkbook(text) {
  if (typeof text !== "string" || !text.trim() || new TextEncoder().encode(text).length > maximum) return null;
  const report = structured(text);
  if (report) return report;
  // Never infer a number from prose or partially accept a malformed table.
  const lines = text.split("\n", 1001);
  if (lines.length > 1000) return null;
  const result = workbookTable({ headers: ["Source"], rows: lines.map(line => [line]) });
  return result && { ...result, rows: lines.length, structured: false };
}

// Match Connect's verify-source.mjs. Only explicit Source cells can reproduce
// a snapshot. The prose fallback also has a Source column, but it is synthetic.
export function workbookSourceText(report) {
  if (report?.structured !== true || !Array.isArray(report.table) || !Array.isArray(report.totals) ||
      !Number.isInteger(report.rows) || report.rows < 1 || report.rows > 1000 ||
      report.table.length !== 1 + report.rows + (report.totals.length ? 1 : 0)) return null;
  const headers = report.table[0];
  if (!Array.isArray(headers)) return null;
  const source = headers.indexOf("Source");
  const heading = headers.indexOf("Heading");
  if (source < 0) return null;
  const rows = report.table.slice(1, 1 + report.rows);
  // Workbook cells allow CR and LF. A source line must occupy exactly one row.
  const line = value => typeof value === "string" && !/[\r\n]/.test(value);
  if (!workbookTable({ headers, rows }) || !headers.every(line)) return null;
  const lines = [];
  if (heading >= 0) {
    const title = rows[0][heading];
    if (!line(title) || !rows.every(row => row[heading] === title)) return null;
    lines.push(title);
  }
  for (const row of rows) {
    if (!line(row[source])) return null;
    lines.push(row[source]);
  }
  return lines.join("\n");
}

export function downloadWorkbook({ table }) {
  const bytes = workbook(table, "Report");
  const blob = new Blob([bytes], { type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" });
  const url = URL.createObjectURL(blob);
  try {
    const link = document.createElement("a");
    link.href = url;
    link.download = "report.xlsx";
    link.click();
  } finally {
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
}
