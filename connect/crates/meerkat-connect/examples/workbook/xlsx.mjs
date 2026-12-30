const utf8 = new TextEncoder();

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
  return typeof value === "string" && value.length <= 4096 &&
    !/[\x00-\x08\x0b\x0c\x0e-\x1f\ud800-\udfff\ufffe\uffff]/u.test(value);
}

// Validate the complete JSON request before encoding or opening an output file.
export function workbookTable(args) {
  if (!args || typeof args !== "object" || Array.isArray(args)) return null;
  const { headers, rows, sum_columns: sums = [] } = args;
  if (Object.keys(args).some(k => !["headers", "rows", "sum_columns"].includes(k)) ||
      !Array.isArray(headers) || headers.length < 1 || headers.length > 26 ||
      new Set(headers).size !== headers.length ||
      !headers.every(h => typeof h === "string" && h.trim() && h.length <= 128 && validCell(h)) ||
      !Array.isArray(rows) || !rows.length || rows.length > 1000 ||
      !rows.every(r => Array.isArray(r) && r.length === headers.length && r.every(validCell)) ||
      !Array.isArray(sums) || sums.length > headers.length || new Set(sums).size !== sums.length ||
      !sums.every(h => headers.includes(h)) ||
      utf8.encode(JSON.stringify(args)).length > 512 * 1024) return null;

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
  return { table, totals };
}

// ZIP uses the reflected CRC-32 polynomial.
const crcTable = Uint32Array.from({ length: 256 }, (_, value) => {
  for (let bit = 0; bit < 8; bit++) {
    value = (value >>> 1) ^ (value & 1 ? 0xedb88320 : 0);
  }
  return value;
});

function crc32(bytes) {
  let value = 0xffffffff;
  for (const byte of bytes) value = (value >>> 8) ^ crcTable[(value ^ byte) & 0xff];
  return (value ^ 0xffffffff) >>> 0;
}

// Tiny uncompressed ZIP for the five fixed OOXML parts, all encoded as UTF-8.
// Supply the table from workbookTable and a fixed sheet name such as "Report".
export function workbook(table, sheetName) {
  const office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
  const sheet = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
  const pkg = "http://schemas.openxmlformats.org/package/2006";
  const mime = "application/vnd.openxmlformats-officedocument.spreadsheetml";
  const relationship = (type, target) =>
    `<Relationships xmlns="${pkg}/relationships">
       <Relationship Id="rId1" Type="${office}/${type}" Target="${target}"/>
     </Relationships>`;
  const rows = table.map((cells, i) =>
    `<row r="${i+1}">${cells.map((value,j) => cell(value, String.fromCharCode(65+j)+(i+1))).join("")}</row>`).join("");
  const parts = {
    "[Content_Types].xml": `<Types xmlns="${pkg}/content-types">
      <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
      <Default Extension="xml" ContentType="application/xml"/>
      <Override PartName="/xl/workbook.xml" ContentType="${mime}.sheet.main+xml"/>
      <Override PartName="/xl/worksheets/sheet1.xml" ContentType="${mime}.worksheet+xml"/>
    </Types>`,
    "_rels/.rels": relationship("officeDocument", "xl/workbook.xml"),
    "xl/workbook.xml": `<workbook xmlns="${sheet}" xmlns:r="${office}">
      <sheets><sheet name="${sheetName}" sheetId="1" r:id="rId1"/></sheets>
    </workbook>`,
    "xl/_rels/workbook.xml.rels": relationship("worksheet", "worksheets/sheet1.xml"),
    "xl/worksheets/sheet1.xml": `<worksheet xmlns="${sheet}"><sheetData>${rows}</sheetData></worksheet>`,
  };
  const files = Object.entries(parts).map(([path, xml]) => ({
    name: utf8.encode(path), bytes: utf8.encode(xml),
  }));
  const index = files.reduce((n, { name, bytes }) => n + 30 + name.length + bytes.length, 0);
  const end = files.reduce((n, { name }) => n + 46 + name.length, index);
  const archive = new Uint8Array(end + 22);
  const view = new DataView(archive.buffer);
  let offset = 0;
  let record = index;
  for (const { name, bytes } of files) {
    view.setUint32(offset, 0x04034b50, true);
    view.setUint16(offset + 4, 20, true);
    view.setUint16(offset + 12, 33, true); // 1980-01-01
    view.setUint32(offset + 14, crc32(bytes), true);
    view.setUint32(offset + 18, bytes.length, true);
    view.setUint32(offset + 22, bytes.length, true);
    view.setUint16(offset + 26, name.length, true);
    archive.set(name, offset + 30);
    archive.set(bytes, offset + 30 + name.length);

    view.setUint32(record, 0x02014b50, true);
    view.setUint16(record + 4, 20, true);
    // Both headers share the fields from version needed through extra length.
    archive.copyWithin(record + 6, offset + 4, offset + 30);
    view.setUint32(record + 42, offset, true);
    archive.set(name, record + 46);
    record += 46 + name.length;
    offset += 30 + name.length + bytes.length;
  }
  view.setUint32(end, 0x06054b50, true);
  view.setUint16(end + 8, files.length, true);
  view.setUint16(end + 10, files.length, true);
  view.setUint32(end + 12, end - index, true);
  view.setUint32(end + 16, index, true);
  return archive;
}

// Inline string cells never become formulas or active hyperlinks. Escape
// OOXML control sequences before XML escaping so literal codes survive.
function cell(value, ref) {
  if (value === null) return `<c r="${ref}"/>`;
  if (typeof value === "number") return `<c r="${ref}"><v>${value}</v></c>`;
  if (typeof value === "boolean") return `<c r="${ref}" t="b"><v>${Number(value)}</v></c>`;
  const text = value.replace(/_(?=x[0-9a-f]{4}_)/gi, "_x005F_")
    .replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;")
    .replaceAll("\r", "&#13;");
  return `<c r="${ref}" t="inlineStr"><is><t xml:space="preserve">${text}</t></is></c>`;
}
