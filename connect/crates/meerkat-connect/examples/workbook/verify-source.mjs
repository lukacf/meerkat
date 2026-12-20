import { createHash } from "node:crypto";
import * as sourceFS from "node:fs";

function sourceLine(value) {
  return typeof value === "string" && value.length <= 4096 &&
    value.isWellFormed() && !/[\x00-\x08\x0a-\x1f\ufffe\uffff]/u.test(value);
}

function sourceColumns(args, digest) {
  if (typeof digest !== "string" || !/^[0-9a-f]{64}$/.test(digest) ||
      !args || typeof args !== "object" || Array.isArray(args)) return null;
  const { headers, rows } = args;
  if (!Array.isArray(headers) || !headers.length || headers.length > 26 ||
      new Set(headers).size !== headers.length ||
      !Array.isArray(rows) || !rows.length || rows.length > 1000) return null;
  for (const header of headers) {
    if (!sourceLine(header) || header.length > 128 || !/\S/u.test(header)) return null;
  }
  const source = headers.indexOf("Source");
  if (source === -1) return null;
  for (const row of rows) {
    if (!Array.isArray(row) || row.length !== headers.length) return null;
    for (const value of row) {
      if (value !== null && typeof value !== "string" && typeof value !== "boolean" &&
          !Number.isFinite(value)) return null;
    }
  }
  return { source, heading: headers.indexOf("Heading") };
}

// The pin comes from the operator, never from the proposed workbook.
// Empty lines (including a final one) have their own Source cells.
export function matchesSource(args, digest) {
  const columns = sourceColumns(args, digest);
  if (!columns) return false;
  const { source, heading } = columns;
  const lines = [];
  for (const row of args.rows) {
    if (!sourceLine(row[source])) return false;
    if (heading !== -1) {
      if (!sourceLine(row[heading])) return false;
      if (!lines.length) lines.push(row[heading]);
      else if (row[heading] !== lines[0]) return false;
    }
    lines.push(row[source]);
  }
  return createHash("sha256").update(lines.join("\n"), "utf8").digest("hex") === digest;
}

function readSourceLines(path, digest) {
  if (typeof path !== "string" || sourceFS.realpathSync(path) !== path) return null;
  const { O_RDONLY, O_NOFOLLOW, O_NONBLOCK } = sourceFS.constants;
  const fd = sourceFS.openSync(path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
  try {
    const file = sourceFS.fstatSync(fd);
    if (!file.isFile() || file.uid !== process.getuid() || (file.mode & 0o077) ||
        file.size > 512 * 1024) return null;
    // Bound the read even if the file grows after fstat. One extra byte detects growth.
    const bytes = Buffer.alloc(file.size + 1);
    let length = 0;
    while (length < bytes.length) {
      const count = sourceFS.readSync(fd, bytes, length, bytes.length - length);
      if (!count) break;
      length += count;
    }
    if (length !== file.size) return null;
    const content = bytes.subarray(0, length);
    if (createHash("sha256").update(content).digest("hex") !== digest) return null;
    // Keep any leading BOM as part of the first cell.
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(content).split("\n");
  } finally {
    sourceFS.closeSync(fd);
  }
}

export function prepareSource(args, digest, path) {
  const columns = sourceColumns(args, digest);
  if (!columns) return false;
  let lines;
  try {
    lines = readSourceLines(path, digest);
  } catch {
    return false;
  }
  const { source, heading } = columns;
  const offset = heading === -1 ? 0 : 1;
  if (!lines || lines.length !== args.rows.length + offset) return false;

  // Stage the substitutions so a rejected call leaves the entire request untouched.
  const rows = args.rows.map((row, index) => {
    const copy = row.slice();
    if (copy[source] === null) copy[source] = lines[index + offset];
    if (heading !== -1 && copy[heading] === null) copy[heading] = lines[0];
    return copy;
  });
  if (!matchesSource({ headers: args.headers, rows }, digest)) return false;
  args.rows = rows;
  return true;
}
