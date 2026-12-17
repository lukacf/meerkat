import { lstatSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { crc32 } from "node:zlib";

// Tiny uncompressed ZIP for the five fixed OOXML parts, all encoded as UTF-8.
function workbook(numbers) {
  const office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
  const sheet = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
  const pkg = "http://schemas.openxmlformats.org/package/2006";
  const mime = "application/vnd.openxmlformats-officedocument.spreadsheetml";
  const relationship = (type, target) =>
    `<Relationships xmlns="${pkg}/relationships">
       <Relationship Id="rId1" Type="${office}/${type}" Target="${target}"/>
     </Relationships>`;
  const rows = numbers.map((n, i) =>
    `<row r="${i + 1}"><c r="A${i + 1}"><v>${n}</v></c></row>`).join("");
  const parts = {
    "[Content_Types].xml": `<Types xmlns="${pkg}/content-types">
      <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
      <Default Extension="xml" ContentType="application/xml"/>
      <Override PartName="/xl/workbook.xml" ContentType="${mime}.sheet.main+xml"/>
      <Override PartName="/xl/worksheets/sheet1.xml" ContentType="${mime}.worksheet+xml"/>
    </Types>`,
    "_rels/.rels": relationship("officeDocument", "xl/workbook.xml"),
    "xl/workbook.xml": `<workbook xmlns="${sheet}" xmlns:r="${office}">
      <sheets><sheet name="Launch" sheetId="1" r:id="rId1"/></sheets>
    </workbook>`,
    "xl/_rels/workbook.xml.rels": relationship("worksheet", "worksheets/sheet1.xml"),
    "xl/worksheets/sheet1.xml": `<worksheet xmlns="${sheet}"><sheetData>${rows}</sheetData></worksheet>`,
  };
  const files = [];
  const directory = [];
  let offset = 0;
  for (const [path, xml] of Object.entries(parts)) {
    const name = Buffer.from(path);
    const bytes = Buffer.from(xml);
    const header = Buffer.alloc(30);
    header.writeUInt32LE(0x04034b50);
    header.writeUInt16LE(20, 4);
    header.writeUInt16LE(33, 12); // 1980-01-01
    header.writeUInt32LE(crc32(bytes), 14);
    header.writeUInt32LE(bytes.length, 18);
    header.writeUInt32LE(bytes.length, 22);
    header.writeUInt16LE(name.length, 26);
    files.push(header, name, bytes);

    const record = Buffer.alloc(46);
    record.writeUInt32LE(0x02014b50);
    record.writeUInt16LE(20, 4);
    header.copy(record, 6, 4);
    record.writeUInt32LE(offset, 42);
    directory.push(record, name);
    offset += header.length + name.length + bytes.length;
  }
  const index = Buffer.concat(directory);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50);
  end.writeUInt16LE(Object.keys(parts).length, 8);
  end.writeUInt16LE(Object.keys(parts).length, 10);
  end.writeUInt32LE(index.length, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...files, index, end]);
}

function invoke(args) {
  const { values } = args;
  if (Object.keys(args).length !== 1 || !Array.isArray(values) || values.length !== 3 ||
      !values.every(n => Number.isSafeInteger(n) && Math.abs(n) <= 1000000)) return null;

  const output = process.argv[2];
  const dir = lstatSync(output);
  if (!dir.isDirectory() || dir.uid !== process.getuid() || (dir.mode & 0o077) ||
      realpathSync(output) !== output) throw new Error("Private output directory required");
  const sum = values.reduce((a, b) => a + b);
  const file = "launch.xlsx";
  writeFileSync(join(output, file), workbook([...values, sum]), { flag: "wx", mode: 0o600 });
  return { file, sum };
}
