#!/usr/bin/env node
"use strict";

const fs = require("node:fs");
const path = require("node:path");
const ts = require("typescript");

// `--project <dir>` reads another directory's tsconfig.contracts.json and
// baseline: the check's own rows judge it on small projects that way.
const flag = process.argv.indexOf("--project");
const project = flag >= 0 && process.argv[flag + 1] ? path.resolve(process.argv[flag + 1]) : __dirname;
const BASELINE = "typecheck-contracts-baseline.json";
const baseline = JSON.parse(fs.readFileSync(path.join(project, BASELINE), "utf8"));
const repoRoot = path.resolve(project, "..");
const configPath = path.join(project, "tsconfig.contracts.json");
const loaded = ts.readConfigFile(configPath, ts.sys.readFile);
const parsed = ts.parseJsonConfigFileContent(loaded.config, ts.sys, project, undefined, configPath);
const program = ts.createProgram(parsed.fileNames, parsed.options);
const diagnostics = [...(loaded.error ? [loaded.error] : []), ...parsed.errors, ...ts.getPreEmitDiagnostics(program)];
const signature = diagnostic => JSON.stringify({ file: diagnostic.file ? path.relative(repoRoot, diagnostic.file.fileName).split(path.sep).join("/") : null, code: diagnostic.code, message: ts.flattenDiagnosticMessageText(diagnostic.messageText, "\n") });
// Explicit pre-existing diagnostic debt only. No diagnostic is ignored by code,
// directory or line. Counted exact signatures prevent an extra instance hiding.
const allowed = new Map(baseline.diagnostics.map(item => [JSON.stringify({ file: item.file, code: item.code, message: item.message }), item.count]));
const unexpected = [];
let known = 0;
for (const diagnostic of diagnostics) {
  const key = signature(diagnostic);
  const count = allowed.get(key) || 0;
  if (count > 0) { allowed.set(key, count - 1); known += 1; }
  else unexpected.push(diagnostic);
}
const host = { getCanonicalFileName: file => file, getCurrentDirectory: () => repoRoot, getNewLine: () => "\n" };
if (unexpected.length) process.stderr.write(ts.formatDiagnosticsWithColorAndContext(unexpected, host));
// The baseline is exact: an entry no diagnostic answers any more fails the
// check too, so it leaves in the change that corrects its error and cannot
// stay behind to allow that error again.
let removed = 0;
for (const [key, count] of allowed) {
  if (count <= 0) continue;
  const entry = JSON.parse(key);
  removed += count;
  process.stderr.write(`no longer present, remove it from ${BASELINE}: ${entry.file} TS${entry.code} x${count}: ${entry.message.split("\n")[0]}\n`);
}
process.stdout.write(`TypeScript ${ts.version}: public core/components, stock entrypoint and shared host contracts; ${unexpected.length} new errors, ${known} documented pre-existing diagnostics${removed ? `, ${removed} baseline diagnostics no longer present` : ""}.\n`);
process.exitCode = unexpected.length || removed ? 1 : 0;
