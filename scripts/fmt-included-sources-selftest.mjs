#!/usr/bin/env node
// Contract of scripts/fmt-included-sources.mjs: the step that formats the
// Rust sources a crate mounts with `include!`, which `cargo fmt` does not
// reach.
//
// On this repository: the list fits the workspace (every `.rs` file a
// workspace source mounts with `include!` is listed, every listed file is
// mounted, and no `include!` names its file by a computed path).
//
// On fixture trees, with the repository's own rustfmt:
//   - a mount that is not listed stops the run before rustfmt starts, and
//     the message names the file and the line that mounts it;
//   - a listed file that nothing mounts, or that does not exist, stops it;
//   - an `include!` whose path is computed stops it, unless the path is a
//     file of the build directory;
//   - a fixture text (`.rs.txt`), another kind of file, a literal whose file
//     does not exist, the text of a comment or of a string and a mount
//     outside the workspace's members are not mounts;
//   - a check fails on an unformatted listed file and changes nothing, the
//     format pass rewrites that file alone, and a check then passes;
//   - the edition handed to rustfmt is the workspace's.
// Run by `make ci-lanes-selftest`.

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  INCLUDED_SOURCES,
  includedSourceMounts,
  listProblems,
  repoRustfmt,
  run,
  rustfmtArguments,
  workspaceEdition,
  workspaceMemberRoots,
} from "./fmt-included-sources.mjs";

const repository = resolve(dirname(fileURLToPath(import.meta.url)), "..");
let checks = 0;
const check = (body) => {
  body();
  checks += 1;
};

// This repository: the list and the mounts are the same set.
check(() => {
  assert.deepEqual(listProblems(repository, INCLUDED_SOURCES), [], "the list fits the workspace");
  const mounted = [...new Set(includedSourceMounts(repository).map((mount) => mount.path))].sort();
  assert.deepEqual(mounted, [...INCLUDED_SOURCES].sort(), "every mounted source is listed, and nothing else");
});

const MANIFEST = `[workspace]
resolver = "2"
members = [
    "crates/*",  # a comment that names "another" path
    # a comment line
    "tools/one",
]
default-members = [
    "crates/*",
]
[workspace.package]
version = "0.0.0"
edition = "2021"
`;
const FORMATTED = "fn listed() -> u32 {\n    1\n}\n";
const UNFORMATTED = "fn listed( ) -> u32 {\n        1 }\n";
const LIST = ["crates/a/src/inc.rs", "tools/one/shared/part.rs"];

// A workspace of two members. crates/a mounts one Rust source and holds
// seven `include!` texts that mount none (two in a comment, two in strings,
// a released fixture, a style sheet, a file of the build directory);
// tools/one mounts a source outside its src directory, its `include!`
// broken over three lines; `outside` is no member.
function fixture() {
  const root = mkdtempSync(join(tmpdir(), "fmt-included-sources-"));
  const files = {
    "Cargo.toml": MANIFEST,
    "crates/a/src/lib.rs":
      'mod mounted {\n    include!("inc.rs");\n}\n' +
      '// The text of a comment: include!("unmounted.rs") mounts nothing,\n' +
      "// and neither does include!(a_path_in_prose).\n" +
      'const TEXT: &str = "include!(\\"ghost.rs\\")";\n' +
      'const GHOST: &str = r#"include!("ghost.rs");"#;\n' +
      'const FIXTURE: &str = include!("released.rs.txt");\n' +
      'const STYLE: &str = include!("style.css.inc");\n' +
      'include!(concat!(env!("OUT_DIR"), "/generated.rs"));\n',
    "crates/a/src/inc.rs": FORMATTED,
    "crates/a/src/unmounted.rs": FORMATTED,
    "crates/a/src/released.rs.txt": '"a released fixture"\n',
    "crates/a/src/style.css.inc": '"a style"\n',
    "tools/one/src/main.rs": 'include!(\n    "../shared/part.rs"\n);\n\nfn main() {}\n',
    "tools/one/shared/part.rs": FORMATTED.replace("listed", "part"),
    "outside/src/lib.rs": 'include!("stray.rs");\n',
    "outside/src/stray.rs": UNFORMATTED,
  };
  for (const [path, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  }
  return root;
}

const rustfmt = repoRustfmt(repository);
const lines = [];
const report = (line) => lines.push(line);
const read = (root, path) => readFileSync(join(root, path), "utf8");
// The step under test, with rustfmt's own output kept off this test's.
const step = (options) => run({ rustfmt, report, stdio: "ignore", ...options });

const root = fixture();
try {
  check(() => {
    assert.deepEqual(workspaceMemberRoots(MANIFEST), ["crates", "tools/one"]);
    assert.equal(workspaceEdition(MANIFEST), "2021");
    assert.throws(() => workspaceMemberRoots(MANIFEST.replace('"tools/one"', '"tools/*/one"')), /not understood/);
    assert.throws(() => workspaceMemberRoots(MANIFEST.replace('"tools/one",', "tools/one,")), /not understood/);
    assert.throws(() => workspaceEdition(MANIFEST.replace('edition = "2021"\n', "")), /no \[workspace\.package\] edition/);
  });

  // Only the two Rust sources of the members are mounts.
  check(() => {
    assert.deepEqual(includedSourceMounts(root), [
      { path: "crates/a/src/inc.rs", by: "crates/a/src/lib.rs", line: 2 },
      { path: "tools/one/shared/part.rs", by: "tools/one/src/main.rs", line: 1 },
    ]);
    assert.deepEqual(listProblems(root, LIST), []);
  });

  // A list that does not fit the tree, in each way.
  check(() => {
    assert.deepEqual(listProblems(root, ["crates/a/src/inc.rs"]), [
      "tools/one/shared/part.rs is mounted with include! by tools/one/src/main.rs:1 and is not listed: cargo fmt does not reach it",
    ]);
    assert.deepEqual(listProblems(root, [...LIST, "crates/a/src/unmounted.rs"]), [
      "crates/a/src/unmounted.rs is listed and no workspace source mounts it with include!",
    ]);
    assert.deepEqual(listProblems(root, [...LIST, "crates/a/src/gone.rs"]), [
      "crates/a/src/gone.rs is listed and does not exist",
    ]);
    assert.deepEqual(listProblems(root, [...LIST, LIST[0]]), ["a path is listed twice"]);
  });

  // A computed path is refused, not guessed: it may name a source of the
  // tree. The file of the build directory in crates/a is not one.
  check(() => {
    const computed = join(root, "crates/a/src/computed.rs");
    writeFileSync(computed, 'mod again {\n    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/inc.rs"));\n}\n');
    assert.deepEqual(listProblems(root, LIST), [
      "crates/a/src/computed.rs:2 names the file of an include! by something other than one string literal: " +
        "which source it mounts cannot be read here",
    ]);
    lines.length = 0;
    assert.equal(step({ root, list: LIST, check: true }), 2);
    assert.ok(lines.some((line) => line.includes("crates/a/src/computed.rs:2")), lines.join("\n"));
    rmSync(computed);
    assert.deepEqual(listProblems(root, LIST), []);
  });

  // An unlisted mount stops the run before rustfmt starts: the unformatted
  // file is left as it is.
  check(() => {
    writeFileSync(join(root, "crates/a/src/inc.rs"), UNFORMATTED);
    lines.length = 0;
    assert.equal(step({ root, list: ["crates/a/src/inc.rs"], check: false }), 2);
    assert.ok(lines.some((line) => line.includes("tools/one/shared/part.rs is mounted with include! by tools/one/src/main.rs:1")), lines.join("\n"));
    assert.equal(read(root, "crates/a/src/inc.rs"), UNFORMATTED, "rustfmt did not run");
  });

  // A check fails and changes nothing; the format pass rewrites the one
  // unformatted file; a check then passes. The edition is the workspace's.
  check(() => {
    assert.deepEqual(rustfmtArguments(root, LIST, true).slice(0, 3), ["--edition", "2021", "--check"]);
    assert.deepEqual(rustfmtArguments(root, LIST, false).slice(0, 2), ["--edition", "2021"]);
    assert.equal(rustfmtArguments(root, LIST, false).includes("--check"), false);
    const part = read(root, "tools/one/shared/part.rs");
    lines.length = 0;
    assert.equal(step({ root, list: LIST, check: true }), 1, "a check of an unformatted source fails");
    assert.ok(lines.some((line) => line.includes("make fmt")), lines.join("\n"));
    assert.equal(read(root, "crates/a/src/inc.rs"), UNFORMATTED, "a check changes nothing");
    assert.equal(step({ root, list: LIST, check: false }), 0);
    assert.equal(read(root, "crates/a/src/inc.rs"), FORMATTED, "the format pass formats the source");
    assert.equal(read(root, "tools/one/shared/part.rs"), part, "and leaves a formatted one byte for byte");
    assert.equal(read(root, "outside/src/stray.rs"), UNFORMATTED, "and nothing outside the list");
    assert.equal(step({ root, list: LIST, check: true }), 0);
  });

  // A rustfmt that cannot start is an error of the step, not a pass.
  check(() => {
    lines.length = 0;
    assert.equal(step({ root, list: LIST, check: true, rustfmt: join(root, "no-such-rustfmt") }), 2);
    assert.ok(lines.some((line) => line.includes("could not run")), lines.join("\n"));
  });
} finally {
  rmSync(root, { recursive: true, force: true });
}

console.log(`fmt-included-sources contracts hold (${checks} checks)`);
