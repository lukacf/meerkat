#!/usr/bin/env node
// Formats, or checks the formatting of, the Rust sources that a crate mounts
// with `include!`.
//
// `cargo fmt --all` hands rustfmt the root files of every workspace crate,
// and rustfmt goes on from there through `mod` declarations only. A source
// mounted with `include!("<file>.rs")` is never visited: `make fmt` leaves it
// as it is and `make fmt-check` passes whatever it holds. Those sources are
// listed in INCLUDED_SOURCES below, the one place that names them, and handed
// to the same rustfmt with the workspace's edition.
//
//   node scripts/fmt-included-sources.mjs           format them in place
//   node scripts/fmt-included-sources.mjs --check   exit 1 when one is not formatted
//   node scripts/fmt-included-sources.mjs --list    print the list, one path per line
//
// `make fmt` and `make fmt-check` run it after `cargo fmt --all`, and so do
// the two hooks of .pre-commit-config.yaml that stand beside the `cargo fmt`
// hooks (`fmt-included-sources-fix` on a commit, `fmt-included-sources` on a
// push).
//
// The list cannot go stale silently. Every run first reads the Rust sources
// of the workspace's members and stops, before rustfmt starts, when
//   - a `.rs` file that one of them mounts with `include!` is not listed,
//   - a listed file is mounted by none of them any more, or does not exist,
//   - an `include!` names its file by anything but one string literal (a
//     computed path), which this script cannot follow.
// scripts/fmt-included-sources-selftest.mjs (in `make ci-lanes-selftest`)
// holds that check to its contract on fixture trees.

import { spawnSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// The Rust sources mounted with `include!`, as paths from the repository
// root. The codegen crate mounts the artifacts files, and xtask also
// mounts artifacts.rs. The seat guard audit uses the DSL parser and AST.
export const INCLUDED_SOURCES = [
  "crates/meerkat-machine-codegen/src/artifacts.rs",
  "crates/meerkat-machine-codegen/src/artifacts_tests.rs",
  "crates/meerkat-machine-dsl-core/src/ast.rs",
  "crates/meerkat-machine-dsl-core/src/parse.rs",
];

const SKIPPED_DIRECTORIES = new Set([".git", "node_modules", "target"]);

// An `include!` invocation, up to its argument, and the two arguments this
// script reads: one string literal (plain or raw) before the closing
// delimiter, and a file of the build directory, which is no source of this
// tree (`include!(concat!(env!("OUT_DIR"), ...))`).
const INCLUDE = /\binclude!\s*[(\[{]\s*/g;
const LITERAL_ARGUMENT = /^(?:r(#*))?"([^"\n]*)"\1\s*[)\]}]/;
const BUILD_OUTPUT_ARGUMENT = /^concat!\s*\(\s*env!\s*\(\s*"OUT_DIR"\s*\)/;

const posix = (path) => path.split(sep).join("/");
const order = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

// The directories that hold the workspace's members, from the root
// manifest: `crates/*` gives `crates`, a plain path gives itself. The list
// is read as the manifest writes it, one member a line (a comment may
// follow it); any other line of the list and any other glob is refused, not
// guessed.
export function workspaceMemberRoots(manifest) {
  const table = manifest.match(/^\[workspace\]\s*$([\s\S]*?)(?=^\[|(?![\s\S]))/m);
  const members = table && table[1].match(/^members\s*=\s*\[\s*$([\s\S]*?)^\]/m);
  if (!members) throw new Error("the root Cargo.toml has no [workspace] members list of one member a line");
  const roots = [];
  for (const line of members[1].split("\n")) {
    if (/^\s*(#.*)?$/.test(line)) continue;
    const entry = line.match(/^\s*"([^"]+)"\s*,?\s*(#.*)?$/);
    if (!entry) throw new Error(`workspace members line ${JSON.stringify(line.trim())} is not understood`);
    const root = entry[1].endsWith("/*") ? entry[1].slice(0, -2) : entry[1];
    if (/[*?[\]{}]/.test(root)) throw new Error(`workspace member pattern ${JSON.stringify(entry[1])} is not understood`);
    roots.push(root);
  }
  if (roots.length === 0) throw new Error("the root Cargo.toml lists no workspace member");
  return roots;
}

// The edition `cargo fmt` gives rustfmt for a crate that takes the
// workspace's, as the crates that mount the listed sources do:
// `[workspace.package] edition`.
export function workspaceEdition(manifest) {
  const table = manifest.match(/^\[workspace\.package\]\s*$([\s\S]*?)(?=^\[|(?![\s\S]))/m);
  const edition = table && table[1].match(/^edition\s*=\s*"(\d{4})"\s*$/m);
  if (!edition) throw new Error("the root Cargo.toml has no [workspace.package] edition");
  return edition[1];
}

function rustSources(directory, found) {
  let entries;
  try {
    entries = readdirSync(directory, { withFileTypes: true });
  } catch (error) {
    if (error.code === "ENOENT") return found;
    throw error;
  }
  for (const entry of entries) {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) {
      if (!SKIPPED_DIRECTORIES.has(entry.name)) rustSources(path, found);
    } else if (entry.isFile() && entry.name.endsWith(".rs")) {
      found.push(path);
    }
  }
  return found;
}

// Every `include!` in the Rust sources of the workspace's members, outside
// `//` comments and the text of a string that escapes its quotes:
//   mounts: `{ path, by, line }` for one string literal that names an
//     existing `.rs` file of the tree. A literal with another ending (a
//     released fixture such as `...rs.txt`) is no Rust source for rustfmt,
//     and one whose file does not exist is the text of a test, not a mount.
//   unread: `{ by, line }` for an argument that is neither one string
//     literal nor a file of the build directory.
// Paths are from `root`; both lists are sorted.
function includes(root) {
  const manifest = readFileSync(join(root, "Cargo.toml"), "utf8");
  const mounts = [];
  const unread = [];
  for (const memberRoot of workspaceMemberRoots(manifest)) {
    for (const source of rustSources(join(root, memberRoot), [])) {
      const text = readFileSync(source, "utf8");
      if (!text.includes("include!")) continue;
      const by = posix(relative(root, source));
      for (const match of text.matchAll(INCLUDE)) {
        const lineStart = text.lastIndexOf("\n", match.index) + 1;
        if (text.slice(lineStart, match.index).includes("//")) continue;
        const line = text.slice(0, match.index).split("\n").length;
        const after = match.index + match[0].length;
        const argument = text.slice(after, after + 400);
        // No Rust token starts with a backslash: this is text in a string.
        if (argument.startsWith("\\")) continue;
        const literal = argument.match(LITERAL_ARGUMENT);
        if (!literal) {
          if (!BUILD_OUTPUT_ARGUMENT.test(argument)) unread.push({ by, line });
          continue;
        }
        if (!literal[2].endsWith(".rs")) continue;
        const target = resolve(dirname(source), literal[2]);
        const fromRoot = relative(root, target);
        if (fromRoot.startsWith("..") || !existsSync(target) || !statSync(target).isFile()) continue;
        mounts.push({ path: posix(fromRoot), by, line });
      }
    }
  }
  mounts.sort((a, b) => order(a.path, b.path) || order(a.by, b.by) || a.line - b.line);
  unread.sort((a, b) => order(a.by, b.by) || a.line - b.line);
  return { mounts, unread };
}

// Every mount of an existing `.rs` file by a Rust source of a workspace
// member: `{ path, by, line }`, paths from `root`, sorted.
export function includedSourceMounts(root) {
  return includes(root).mounts;
}

// What is wrong with `list` for the tree at `root`: one sentence each.
export function listProblems(root, list) {
  const problems = [];
  const { mounts, unread } = includes(root);
  const listed = new Set(list);
  if (listed.size !== list.length) problems.push("a path is listed twice");
  for (const mount of mounts) {
    if (!listed.has(mount.path)) {
      problems.push(
        `${mount.path} is mounted with include! by ${mount.by}:${mount.line} and is not listed: ` +
          "cargo fmt does not reach it",
      );
    }
  }
  const mounted = new Set(mounts.map((mount) => mount.path));
  for (const path of list) {
    if (!existsSync(join(root, path))) problems.push(`${path} is listed and does not exist`);
    else if (!mounted.has(path)) problems.push(`${path} is listed and no workspace source mounts it with include!`);
  }
  for (const use of unread) {
    problems.push(
      `${use.by}:${use.line} names the file of an include! by something other than one string literal: ` +
        "which source it mounts cannot be read here",
    );
  }
  return problems;
}

// The rustfmt of the pinned toolchain, as scripts/repo-cargo resolves it for
// `cargo fmt`; the `rustfmt` on PATH where the wrapper names none.
export function repoRustfmt(root) {
  const wrapper = join(root, "scripts", "repo-cargo");
  if (existsSync(wrapper)) {
    const printed = spawnSync(wrapper, ["--print-env"], { cwd: root, encoding: "utf8" });
    const line = printed.status === 0 ? printed.stdout.split("\n").find((entry) => entry.startsWith("RUSTFMT=")) : undefined;
    const path = line ? line.slice("RUSTFMT=".length).trim() : "";
    if (path && existsSync(path)) return path;
  }
  return "rustfmt";
}

// The rustfmt arguments for `list`: the edition first, as cargo fmt passes
// it, then `--check` for a check, then the files.
export function rustfmtArguments(root, list, check) {
  const edition = workspaceEdition(readFileSync(join(root, "Cargo.toml"), "utf8"));
  return ["--edition", edition, ...(check ? ["--check"] : []), ...list.map((path) => join(root, path))];
}

// Format (`check` false) or check the listed sources of the tree at `root`.
// 0: formatted, or all formatted already; 1: a check found a difference;
// 2: the list does not fit the tree, or rustfmt could not run. `report`
// receives each line for the person at the terminal, and rustfmt writes to
// the terminal itself unless `stdio` says otherwise.
export function run({
  root,
  list,
  check,
  rustfmt,
  stdio = "inherit",
  report = (line) => process.stderr.write(`${line}\n`),
}) {
  const problems = listProblems(root, list);
  if (problems.length > 0) {
    report("fmt-included-sources: the list of sources mounted with include! does not fit the workspace:");
    for (const problem of problems) report(`  ${problem}`);
    report("  the list is INCLUDED_SOURCES in scripts/fmt-included-sources.mjs");
    return 2;
  }
  const result = spawnSync(rustfmt, rustfmtArguments(root, list, check), { cwd: root, stdio });
  if (result.error) {
    report(`fmt-included-sources: ${rustfmt} could not run: ${result.error.message}`);
    return 2;
  }
  if (result.status === 0) return 0;
  if (check && result.status === 1) {
    report("fmt-included-sources: a source mounted with include! is not formatted; `make fmt` formats it");
    return 1;
  }
  report(`fmt-included-sources: ${rustfmt} ended with ${result.status === null ? `signal ${result.signal}` : `status ${result.status}`}`);
  return 2;
}

function main(argv) {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  if (argv.length === 1 && argv[0] === "--list") {
    for (const path of INCLUDED_SOURCES) process.stdout.write(`${path}\n`);
    return 0;
  }
  if (argv.length > 1 || (argv.length === 1 && argv[0] !== "--check")) {
    process.stderr.write("usage: node scripts/fmt-included-sources.mjs [--check | --list]\n");
    return 2;
  }
  return run({ root, list: INCLUDED_SOURCES, check: argv[0] === "--check", rustfmt: repoRustfmt(root) });
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  process.exit(main(process.argv.slice(2)));
}
