import { lstatSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";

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
  writeFileSync(join(output, file), workbook([...values, sum].map(v => [v]), "Launch"), { flag: "wx", mode: 0o600 });
  return { file, sum };
}
