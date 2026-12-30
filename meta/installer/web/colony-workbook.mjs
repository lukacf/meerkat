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

// Accept only a whole, rectangular pipe table. Keep the original text
// available as a separate choice. Do not evaluate Markdown or HTML in cells.
export function reviewPipeTable(text) {
  if (typeof text !== "string" || text.length > maximum ||
      new TextEncoder().encode(text).length > maximum) return null;
  const lines = text.replace(/\r?\n$/, "").split(/\r?\n/, 1003);
  if (lines.length < 3 || lines.length > 1002) return null;
  const parsed = [];
  for (const line of lines) {
    const row = line.trim();
    if (!row.startsWith("|") || !row.endsWith("|") || row.includes("\\|") ||
        row.includes("`") || line.includes("\r")) return null;
    const cells = row.slice(1, -1).split("|", 27).map(value => value.trim());
    if (cells.length < 2 || cells.length > 26 || (parsed.length && cells.length !== parsed[0].length)) return null;
    parsed.push(cells);
  }
  const [headers, separators, ...rows] = parsed;
  const divider = cells => cells.every(value => /^:?-{3,}:?$/.test(value));
  if (!divider(separators) || rows.some(divider)) return null;
  // Only whole columns of canonical, exactly round-tripping decimals.
  // The shared writer applies the final precision and size checks.
  const numeric = [];
  for (const [index, name] of headers.entries()) {
    if (/(?:^|[\s_-])ids?$/i.test(name) || /^(original|source|heading)$/i.test(name)) continue;
    if (!rows.every(row => /^-?(?:0|[1-9]\d{0,14})(?:\.\d{1,6})?$/.test(row[index]) &&
        String(Number(row[index])) === row[index])) continue;
    numeric.push(name);
    for (const row of rows) row[index] = Number(row[index]);
  }
  const result = workbookTable({ headers, rows });
  return result && { ...result, rows: rows.length, structured: true, numeric };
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
  // Pipe-table padding and separators have been removed during review.
  if (report?.numeric || report?.structured !== true || !Array.isArray(report.table) || !Array.isArray(report.totals) ||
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
