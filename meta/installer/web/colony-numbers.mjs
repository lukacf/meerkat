import { workbookTable } from "../../../connect/crates/meerkat-connect/examples/workbook/xlsx.mjs";
import { tokens } from "./colony-workbook.mjs";

const maximum = 512 * 1024;
const tooLarge = "Use a smaller excerpt. The input and the expanded table must each fit in 512 KiB.";
const invalidReader = "Ask the reader for one JSON object with lines containing id, original and numbers, and an empty gaps array.";

function oversized(text) {
  return text.length > maximum || new TextEncoder().encode(text).length > maximum;
}

function field(value) {
  return typeof value === "string" && value.length <= 4096 &&
    !/[\x00-\x08\x0a-\x1f\ud800-\udfff\ufffe\uffff]/u.test(value);
}

// Check the decimal spelling before conversion. Number alone can round a
// long decimal into a value which would pass the workbook's numeric limits.
function exactValue(token) {
  const [whole, decimals = ""] = token.replace(/^[+-]?0*/, "").split(".");
  if (/[1-9]/.test(decimals.slice(6))) return null;
  const fraction = decimals.slice(0, 6).replace(/0+$/, "");
  if (whole.length + fraction.length > 15) return null;
  const literal = (whole || "0") + (fraction ? "." + fraction : "");
  const value = Number(literal);
  if (String(value) !== literal) return null;
  return token[0] === "-" && value ? -value : value;
}

function build(lines, fromReader) {
  const rows = [];
  let size = 0;
  let index = 0;
  for (const line of lines) {
    index++;
    if (fromReader && (!line || typeof line !== "object" || Object.keys(line).length !== 3 ||
        !Array.isArray(line.numbers))) return { error: invalidReader };
    if (!field(line?.id) || !line.id.trim() || !field(line.original)) {
      const format = fromReader ? "Use a nonblank id and a single-line original, both as strings."
        : "Use a nonblank ID, a tab and single-line text.";
      return { error: `Check line ${index}. ${format} Each cell can hold up to 4,096 UTF-16 units.` };
    }
    const { id, original, numbers } = line;
    // Reject notation the strict digit matcher could silently reinterpret.
    if (/[−﹣－]\s*\d|(?:^|[^0-9])\.\d|\d[eE][+-]?\d|(?![0-9])\p{Decimal_Number}/u.test(original)) {
      return { error: `Line ${index} uses unsupported number notation. Check the original for non-ASCII digits or minus signs, leading decimal points or exponents.` };
    }
    const mismatch = `The numbers on line ${index} must match the original text in order, including signs, zeroes and duplicates.`;
    let count = 0;
    for (const [token] of original.matchAll(/[+-]?\d+(?:\.\d+)?/g)) {
      if (fromReader && numbers[count] !== token) return { error: mismatch };
      count++;
      const value = exactValue(token);
      if (value === null) {
        return { error: `Line ${index} has a number that Excel cannot store exactly within 15 significant digits and six decimal places.` };
      }
      if (rows.length >= 1000) return { error: "Choose an excerpt with at most 1,000 numbers." };
      // Bound repeated text before serialization. workbookTable checks the
      // precise UTF-8 size including JSON punctuation and escapes.
      size += id.length + original.length;
      if (size > maximum) return { error: tooLarge };
      rows.push([id, original, value]);
    }
    if (fromReader && count !== numbers.length) return { error: mismatch };
  }
  if (!rows.length) return { error: "No numbers were found in the original text. IDs are excluded." };
  const table = workbookTable({ headers: ["ID", "Original", "Value"], rows });
  return table ? { report: { ...table, rows: rows.length, structured: true } } : { error: tooLarge };
}

// Split on the first tab only. A final line ending does not add an empty record.
function* pastedLines(text) {
  for (let start = 0; start < text.length;) {
    const newline = text.indexOf("\n", start);
    const end = newline < 0 ? text.length : newline;
    const line = text.slice(start, newline >= 0 && text[end - 1] === "\r" ? end - 1 : end);
    const tab = line.indexOf("\t");
    yield tab < 0 ? null : { id: line.slice(0, tab), original: line.slice(tab + 1) };
    start = end + 1;
  }
}

export function withValueTotal(report) {
  const [headers, ...rows] = report.table;
  const table = workbookTable({ headers, rows, sum_columns: ["Value"] });
  return table ? { report: { ...report, ...table } } : { error: "The rebuilt total exceeds the workbook limits." };
}

export function excerptNumbers(text) {
  if (typeof text !== "string" || !text) return { error: "Paste an ID, a tab and the original text on each line." };
  if (oversized(text)) return { error: tooLarge };
  return build(pastedLines(text), false);
}

export function readerNumbers(text, { direct = false } = {}) {
  if (typeof text !== "string" || !/^\s*(?:```(?:json)?\s*)?\{/i.test(text)) return null;
  const readerKey = /"(?:lines|gaps)"\s*:/;
  if (oversized(text)) return readerKey.test(text) ? { error: tooLarge } : null;
  const raw = text.trim();
  const source = raw.match(/^```(?:json)?[ \t]*\r?\n([\s\S]*)\n```$/i)?.[1] ?? raw;
  try {
    const input = JSON.parse(source);
    const lines = Object.hasOwn(input, "lines");
    const gaps = Object.hasOwn(input, "gaps");
    // Only a full extract opts an arbitrary reply into the standalone
    // preview. For a writer comparison, keep rejecting partial inputs.
    if (direct ? !(lines && gaps) : !(lines || gaps)) return null;
    if (Object.keys(input).length !== 2 || !Array.isArray(input.lines) || !Array.isArray(input.gaps) ||
        tokens(source) !== JSON.stringify(input)) return { error: invalidReader };
    if (input.gaps.length) return { error: "The reader reported gaps. Resolve them before creating a number table." };
    return build(input.lines, true);
  } catch {
    return readerKey.test(source) ? { error: invalidReader } : null;
  }
}
