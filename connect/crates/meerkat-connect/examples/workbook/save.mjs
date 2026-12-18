import { closeSync, fsyncSync, linkSync, lstatSync, openSync, realpathSync, unlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { randomUUID } from "node:crypto";

// Use exact decimal arithmetic on the JSON number's shortest representation.
// Restrict inputs and results to Excel's 15 significant digits.
function millionths(value) {
  if (typeof value !== "number" || !Number.isFinite(value) || Math.abs(value) > 999999999999999)
    return null;
  const [integer, fraction = ""] = Math.abs(value).toString().split(".");
  if (fraction.length > 6 || integer.includes("e") ||
      (integer + fraction).replace(/^0+/, "").length > 15) return null;
  return BigInt(integer + fraction.padEnd(6, "0")) * (value < 0 ? -1n : 1n);
}

function total(rows, index) {
  let sum = 0n;
  for (const row of rows) {
    const units = millionths(row[index]);
    if (units === null) return null;
    sum += units;
  }
  const abs = sum < 0n ? -sum : sum;
  const value = Number((sum < 0n ? "-" : "") + String(abs / 1000000n) + "." +
                       String(abs % 1000000n).padStart(6, "0"));
  return millionths(value) === sum ? value : null;
}

function validCell(value) {
  if (value === null || typeof value === "boolean") return true;
  if (typeof value === "number") return millionths(value) !== null;
  return typeof value === "string" && value.length <= 4096 && value.isWellFormed() &&
    !/[\x00-\x08\x0b\x0c\x0e-\x1f\ufffe\uffff]/u.test(value);
}

function invoke(args) {
  const { headers, rows, sum_columns: sums = [] } = args;
  if (Object.keys(args).some(k => !["headers", "rows", "sum_columns"].includes(k)) ||
      !Array.isArray(headers) || headers.length < 1 || headers.length > 26 ||
      new Set(headers).size !== headers.length ||
      !headers.every(h => typeof h === "string" && h.trim() && h.length <= 128 && validCell(h)) ||
      !Array.isArray(rows) || !rows.length || rows.length > 1000 ||
      !rows.every(r => Array.isArray(r) && r.length === headers.length && r.every(validCell)) ||
      !Array.isArray(sums) || sums.length > headers.length || new Set(sums).size !== sums.length ||
      !sums.every(h => headers.includes(h)) ||
      Buffer.byteLength(JSON.stringify(args)) > 512 * 1024) return null;

  const table = [headers, ...rows];
  const totals = [];
  if (sums.length) {
    const line = Array(headers.length).fill(null);
    for (const column of sums) {
      const index = headers.indexOf(column);
      const value = total(rows, index);
      if (value === null) return null;
      line[index] = value;
      totals.push({ column, value });
    }
    table.push(line);
  }

  const output = process.argv[2];
  const dir = lstatSync(output);
  if (!dir.isDirectory() || dir.uid !== process.getuid() || (dir.mode & 0o077) ||
      realpathSync(output) !== output) throw new Error("Private output directory required");
  const file = "report.xlsx";
  const tmp = join(output, "." + randomUUID() + ".tmp");
  const fd = openSync(tmp, "wx", 0o600);
  try {
    try {
      writeFileSync(fd, workbook(table, "Report"));
      fsyncSync(fd);
    } finally {
      closeSync(fd);
    }
    // Publishing the completed inode fails if the chosen name already exists.
    linkSync(tmp, join(output, file));
  } finally {
    unlinkSync(tmp);
  }
  return { file, rows: rows.length, totals };
}
