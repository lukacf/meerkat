import { closeSync, fsyncSync, linkSync, lstatSync, openSync, realpathSync, unlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { randomUUID } from "node:crypto";

function invoke(args) {
  const validated = workbookTable(args);
  if (!validated) return null;
  const { table, totals } = validated;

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
  return { file, rows: args.rows.length, totals };
}
