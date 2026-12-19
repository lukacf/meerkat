import { createHash } from "node:crypto";

// The pin comes from the operator, never from the proposed workbook.
// Empty lines (including a final one) have their own Source cells.
export function matchesSource(args, digest) {
  if (typeof digest !== "string" || !/^[0-9a-f]{64}$/.test(digest) ||
      !args || typeof args !== "object" || Array.isArray(args)) return false;
  const { headers, rows } = args;
  if (!Array.isArray(headers) || !headers.length || headers.length > 26 ||
      new Set(headers).size !== headers.length ||
      !Array.isArray(rows) || !rows.length || rows.length > 1000) return false;

  const singleLine = value => typeof value === "string" && value.length <= 4096 &&
    value.isWellFormed() && !/[\x00-\x08\x0a-\x1f\ufffe\uffff]/u.test(value);
  for (const header of headers) {
    if (!singleLine(header) || header.length > 128 || !/\S/u.test(header)) return false;
  }
  const source = headers.indexOf("Source");
  const heading = headers.indexOf("Heading");
  if (source === -1) return false;

  const lines = [];
  for (const row of rows) {
    if (!Array.isArray(row) || row.length !== headers.length || !singleLine(row[source])) return false;
    for (const value of row) {
      if (value !== null && typeof value !== "string" && typeof value !== "boolean" &&
          !Number.isFinite(value)) return false;
    }
    if (heading !== -1) {
      if (!singleLine(row[heading])) return false;
      if (!lines.length) lines.push(row[heading]);
      else if (row[heading] !== lines[0]) return false;
    }
    lines.push(row[source]);
  }
  return createHash("sha256").update(lines.join("\n"), "utf8").digest("hex") === digest;
}
