#!/usr/bin/env node
"use strict";

// Type check of the files the vitest pass runs. Vitest transforms a test
// file without checking its types, and the contracts type check
// (typecheck-contracts.cjs) reads three fixtures and what they import, so
// until this check no leg read a test file's types.
//
// The program: every file vitest.config.mjs includes and its setup files,
// with the contracts check's compiler options plus the declarations vitest
// gives a test (tsconfig.vitest.json). The file list is read from vitest's
// own configuration, so the two cannot name different files.
//
// The baseline (typecheck-vitest-baseline.json) is exact: every diagnostic
// must be a counted entry of it, and every entry must still be present. A
// new type error fails the check, and so does an entry whose error is gone:
// remove it in the change that corrects it, and the count only goes down.
// Nothing here writes the baseline. A diagnostic the contracts check
// documents in its own baseline (a product file a test imports) is that
// check's and is neither required nor refused here.
//
// It is a package script of its own, beside the contracts check: the two
// programs load different declarations (the contracts check loads none, so
// a public contract cannot lean on an ambient one) and keep their own
// baselines.

const fs = require("node:fs");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const ts = require("typescript");

const CONFIG = "tsconfig.vitest.json";
const VITEST_CONFIG = "vitest.config.mjs";
const BASELINE = "typecheck-vitest-baseline.json";
const CONTRACTS_BASELINE = "typecheck-contracts-baseline.json";
const UNREAD_SETTINGS = ["projects", "workspace", "includeSource", "dir"];

/**
 * A baseline file's entries. Each must be whole: a file (or null), a code,
 * the message, and a count that is a positive integer. A count of zero
 * would be an entry nobody reports, and a fraction would allow one more
 * diagnostic than it says.
 */
function entriesOf(name, baseline) {
  const entries = baseline && baseline.diagnostics;
  if (!Array.isArray(entries)) throw new Error(`${name} holds no diagnostics list`);
  entries.forEach((entry, index) => {
    const whole = entry && (entry.file === null || typeof entry.file === "string") && Number.isInteger(entry.code)
      && typeof entry.message === "string" && Number.isInteger(entry.count) && entry.count > 0;
    if (!whole) throw new Error(`${name} entry ${index + 1} is not a file, a code, a message and a positive whole count`);
  });
  return entries;
}

/**
 * One pattern of vitest's include list as the patterns a tsconfig include
 * understands: `{a,b}` alternatives written out. A pattern in a form this
 * does not know is refused, never skipped.
 */
function includePatterns(pattern) {
  if (typeof pattern !== "string" || !pattern || /[!?()[\]]/.test(pattern)) {
    throw new Error(`vitest include pattern in a form this check does not read: ${JSON.stringify(pattern)}`);
  }
  const brace = /\{([^{}]*)\}/.exec(pattern);
  if (!brace) {
    if (/[{}]/.test(pattern)) throw new Error(`vitest include pattern with an unmatched brace: ${JSON.stringify(pattern)}`);
    return [pattern];
  }
  return brace[1].split(",").flatMap((alternative) =>
    includePatterns(`${pattern.slice(0, brace.index)}${alternative}${pattern.slice(brace.index + brace[0].length)}`));
}

const keyOf = (signature) => JSON.stringify({ file: signature.file, code: signature.code, message: signature.message });
const counted = (entries) => {
  const counts = new Map();
  for (const entry of entries) counts.set(keyOf(entry), (counts.get(keyOf(entry)) || 0) + entry.count);
  return counts;
};

/**
 * Judges the program's diagnostics against the two baselines.
 * `fresh`: indexes of diagnostics neither baseline documents (or documents
 * fewer times). `paid`: entries of this check's baseline, with the count
 * left, that no diagnostic answers any more. `known` and `elsewhere` count
 * the diagnostics this check's baseline and the contracts check's took.
 */
function judge(signatures, ownEntries, contractsEntries) {
  const own = counted(ownEntries);
  const contracts = counted(contractsEntries);
  const fresh = [];
  let known = 0;
  let elsewhere = 0;
  signatures.forEach((signature, index) => {
    const key = keyOf(signature);
    if ((own.get(key) || 0) > 0) { own.set(key, own.get(key) - 1); known += 1; }
    else if ((contracts.get(key) || 0) > 0) { contracts.set(key, contracts.get(key) - 1); elsewhere += 1; }
    else fresh.push(index);
  });
  const paid = [...own.entries()].filter(([, count]) => count > 0).map(([key, count]) => ({ ...JSON.parse(key), count }));
  return { fresh, known, elsewhere, paid };
}

/**
 * The files of one project directory's program: the root its vitest
 * configuration names, the parsed compiler configuration, and the vitest
 * files (the include list's) apart from the setup files. Reads the
 * configuration and the tree; compiles nothing.
 */
async function programFiles(project) {
  const vitest = (await import(pathToFileURL(path.join(project, VITEST_CONFIG)).href)).default;
  // Settings that would give the pass files beyond its include list. This
  // check reads the include list and the setup files only, so a
  // configuration that sets one is refused until the check reads it too.
  const unread = UNREAD_SETTINGS.filter((setting) => vitest.test?.[setting] !== undefined);
  if (unread.length) throw new Error(`${VITEST_CONFIG} sets ${unread.map((setting) => `test.${setting}`).join(", ")}: files this check does not read`);
  const root = path.resolve(project, vitest.root || ".");
  const fromProject = (file) => path.relative(project, path.resolve(root, file)).split(path.sep).join("/");
  const include = (vitest.test?.include || []).flatMap(includePatterns);
  const missing = include.filter((pattern) => !pattern.includes("*") && !fs.existsSync(path.resolve(root, pattern)));
  if (!include.length || missing.length) {
    throw new Error(include.length
      ? `named in ${VITEST_CONFIG} and not found: ${missing.join(", ")}`
      : `${VITEST_CONFIG} includes no file`);
  }
  const setupFiles = [vitest.test?.setupFiles || []].flat().map(fromProject);
  const configPath = path.join(project, CONFIG);
  const loaded = ts.readConfigFile(configPath, ts.sys.readFile);
  const parsed = ts.parseJsonConfigFileContent(
    { ...loaded.config, files: setupFiles, include: include.map(fromProject) }, ts.sys, project, undefined, configPath);
  const setup = new Set(setupFiles.map((file) => path.resolve(project, file).split(path.sep).join("/")));
  return { root, loaded, parsed, files: parsed.fileNames.filter((file) => !setup.has(file)), setupFiles: setupFiles.length };
}

/** The program of one project directory and its diagnostics' signatures. */
async function diagnose(project) {
  const { root, loaded, parsed, files, setupFiles } = await programFiles(project);
  const program = ts.createProgram(parsed.fileNames, parsed.options);
  const diagnostics = [...(loaded.error ? [loaded.error] : []), ...parsed.errors, ...ts.getPreEmitDiagnostics(program)];
  const signatures = diagnostics.map((diagnostic) => ({
    file: diagnostic.file ? path.relative(root, diagnostic.file.fileName).split(path.sep).join("/") : null,
    code: diagnostic.code,
    message: ts.flattenDiagnosticMessageText(diagnostic.messageText, "\n"),
  }));
  return { root, diagnostics, signatures, files: files.length, setupFiles };
}

async function main(project) {
  const read = (name) => entriesOf(name, JSON.parse(fs.readFileSync(path.join(project, name), "utf8")));
  const own = read(BASELINE);
  const contracts = fs.existsSync(path.join(project, CONTRACTS_BASELINE)) ? read(CONTRACTS_BASELINE) : [];
  const contractsKeys = new Set(contracts.map(keyOf));
  const both = own.filter((entry) => contractsKeys.has(keyOf(entry)));
  if (both.length) throw new Error(`${BASELINE} repeats ${both.length} entries of ${CONTRACTS_BASELINE}: ${both.map((entry) => entry.file).join(", ")}`);
  const { root, diagnostics, signatures, files, setupFiles } = await diagnose(project);
  const { fresh, known, elsewhere, paid } = judge(signatures, own, contracts);
  const host = { getCanonicalFileName: (file) => file, getCurrentDirectory: () => root, getNewLine: () => "\n" };
  if (fresh.length) process.stderr.write(ts.formatDiagnosticsWithColorAndContext(fresh.map((index) => diagnostics[index]), host));
  for (const entry of paid) {
    process.stderr.write(`no longer present, remove it from ${BASELINE}: ${entry.file} TS${entry.code} x${entry.count}: ${entry.message.split("\n")[0]}\n`);
  }
  const gone = paid.reduce((sum, entry) => sum + entry.count, 0);
  process.stdout.write(`TypeScript ${ts.version}: ${files} vitest files and ${setupFiles} setup files; ${fresh.length} new errors, ${known} documented pre-existing diagnostics`
    + `${elsewhere ? ` (and ${elsewhere} the contracts check documents)` : ""}${gone ? `, ${gone} baseline diagnostics no longer present` : ""}.\n`);
  return fresh.length || gone ? 1 : 0;
}

module.exports = { diagnose, includePatterns, judge, programFiles };

if (require.main === module) {
  const flag = process.argv.indexOf("--project");
  const project = flag >= 0 && process.argv[flag + 1] ? path.resolve(process.argv[flag + 1]) : __dirname;
  main(project).then(
    (code) => { process.exitCode = code; },
    (error) => { process.stderr.write(`${error.message}\n`); process.exitCode = 2; },
  );
}
