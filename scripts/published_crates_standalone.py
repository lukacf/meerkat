#!/usr/bin/env python3
"""Published crates' tests pass standalone.

A published crate's tests are the tests a downloader runs: plain `cargo test`
inside the unpacked package, with no sibling checkout, no workspace feature
unification and no repository files. This script proves that for every crate
scripts/release-rust-crates.sh lists.

  published_crates_standalone.py census --out DIR [--crate NAME ...]
      [--stack mirror|default] [--allow-dirty]

      Package every selected crate, unpack the archives into a synthetic
      workspace whose [patch.crates-io] points each crate at its unpacked copy,
      and then, one crate at a time (so sibling crates cannot turn features
      on):
        - `cargo test -p C --no-run` with default features (the command a
          downloader types must build);
        - `cargo test -p C --features <declared>` passes, where <declared> is
          the crate's [package.metadata.meerkat.standalone-tests] features;
        - test-name parity: per test target, the standalone test names equal
          the workspace's names for the same package and features (plus
          `workspace-tests` when the crate declares it, as every workspace
          test build of the crate passes), minus the workspace-only tests
          ci/standalone-workspace-only.toml declares.
      --stack mirror (default) sets RUST_MIN_STACK to the workspace's
      .cargo/config.toml value; --stack default leaves Rust's own default, to
      record which targets need the larger stack. --out must not lie under a
      directory with a Cargo configuration (the repository's included): the
      standalone builds run inside it, and a downloader has none.

  published_crates_standalone.py census --out DIR --crate NAME --phase PHASE

      One step of NAME's census: PHASE is package (the packaging and
      unpacking the census starts with, and no command of the check), then
      one command each: naive-build, test, list-standalone, list-workspace.
      The isolated job inserts test-build before test to record the
      declared-feature build separately. It runs no tests and contributes
      no verdict to census.json. Run the five required steps in order
      with the same DIR. Each writes its part to DIR/parts. The last reads
      the parts and writes the census.json the unphased census of NAME
      writes, so that file exists only when every part does. The packaging
      fails as it fails in the unphased census (2 when `cargo package`
      fails, 1 for an oversized crate file). A phase prints
      its command's output as it arrives, each line behind `  | `, and
      writes it to the command's log as the unphased census does. A phase
      exits 1 when its command fails, after writing its part (which records
      the exit code); the later phases still run, as the unphased census
      runs its later commands, and the last phase's exit code is the
      census's: 1 when the row has any problem. A phase whose earlier parts
      are missing or unreadable, or whose own part exists, is a usage error
      before its command runs.

  published_crates_standalone.py guard [--crate NAME ...]

      Static check, no build. For every selected crate:
        - its [package] exclude and the manifest's `excluded` list agree;
        - no packaged Rust file reads outside the package: no include_* or
          #[path] that leaves the package root, no CARGO_MANIFEST_DIR walked
          up with parent() or ".." (inline, or through a same-file string
          constant), no workspace_root/repo_root helper;
        - no packaged test skips itself when a binary or artifact is missing;
        - code under a cfg that needs `workspace-tests` is not scanned: the
          package leaves that feature off, so the code never builds there;
        - the declared test features exist and leave `workspace-tests` off,
          and the packaged README.md prints the test command;
        - the crate's test features (the declared ones, and `workspace-tests`
          when it declares that feature) are on its Bazel unit-test target,
          its lib.rs carries the test-feature canary over exactly them, and
          no path-only self dev-dependency turns them on (the workspace's
          test commands pass them; the edge would make the crate's lib test
          wait for its own library);
        - the lib tests its `workspace-tests` feature gates are the tests
          ci/standalone-workspace-only.toml declares workspace-only for
          src/lib.rs: a gated test is declared, a declared test exists and
          is gated, a declared module holds gated tests only; and the
          feature gates test code only. Read from the sources under the
          census host's configuration (Linux, the crate's default and
          declared test features); a test under a predicate that
          configuration cannot decide, or one a macro expands to, is left
          to the census.
      A flagged line that is not a test escape is listed under the crate's
      `guard_allow` with its reason.

  published_crates_standalone.py floor --product NAME --out DIR
      [--mode pr|release] [--allow-dirty] [--no-build]

      The published-floor check of a product other than Core (ci/products.json:
      meta, connect). In the one workspace a product compiles against the
      in-tree Core (and Connect against the in-tree Meta) through path
      dependencies; a published product requires the versions its manifests
      declare from crates.io. The floor check builds the product's crates the
      way a downloader resolves them:
        - package: a product with a publish order packages those crates
          (`cargo package --no-verify`, every in-repo crate patched to its
          path so packaging resolves) and weighs each crate file (see
          package-size below; a crate above the allowed size fails here,
          stage `package`); an unpublished product's manifests are
          normalized the same way (workspace inheritance resolved, `path`
          dropped from every dependency outside the product);
        - unpack them into a scratch workspace whose [patch.crates-io] covers
          only the product's own crates, with the repository lock as the
          seed and the repository's [env] (the forced LIBSQLITE3_FLAGS);
        - resolve: every other in-repo crate must come from crates.io at the
          declared version (a version crates.io lacks fails here, naming it:
          the product needs an unreleased dependency);
        - build: what a downloader compiles, the product's libraries and
          binaries: `cargo check --workspace --lib --bins` (--mode pr) or
          `cargo build --workspace --lib --bins` (--mode release). Test
          targets are not part of a published crate's contract, and a
          product's packaged tests may read files its package does not ship
          (Meta's lib tests read its tests/ directory, which its package
          leaves out).
      Writes floor.json to --out, with the sha256 of the scratch workspace's
      resolved Cargo.lock (lock_sha256) once resolution succeeded. Exit 1
      names the first failing stage. --no-build stops after the resolve
      stage (package, unpack, cargo metadata) and builds nothing: it only
      verifies that the declared versions resolve, and to which lock; like
      every stage it publishes nothing and writes its files only under --out.

  published_crates_standalone.py floor-needs --product NAME [--root DIR]
      [--covers-report FLOOR_JSON]

      The in-repo crates outside the product that the product's own crates
      depend on, one name a line, sorted: the crates its floor check
      resolves from crates.io, known before any of them is published.
      Cargo's dependency tree of the checkout names them (`cargo tree
      --locked --all-features --target all --edges normal,build,dev` of the
      product's publishing crates, or of all its crates when it publishes
      none): a floor check resolves the unpacked crates as workspace
      members, so for every target, with their optional and their
      development dependencies, and it takes a dependency's own optional
      dependency only where a feature turns it on. One kind of crate the
      resolution takes is not in the tree: a dependency's optional
      dependency that only a weak dependency feature (`dep?/feature`)
      refers to. The lock holds it; the tree shows what the features turn
      on. --root reads another checkout than this script's (a release
      workflow runs its own copy of the script on the release commit).
      With --covers-report it prints a verdict instead of the list and
      exits 1 when the resolution that floor.json records
      (`registry_dependencies`) lists a crate the tree does not name. A
      crate only the tree names fails nothing: the record is the
      resolution of the default features, which leaves out a product
      crate's own optional dependency that no default feature enables,
      and the lock holds that crate.

  published_crates_standalone.py package-size --product NAME --package-dir DIR

      Weigh the crate files another step packaged into DIR (a Cargo target
      directory's `package/`): one archive for each crate the product
      publishes (ci/products.json), none for a product that publishes none.
      It packages nothing. crates.io refuses a crate file above 10 MiB; a
      file above 9.5 MiB fails here, with the heaviest top-level entries of
      its package. A missing archive is a usage error, never a pass. The
      census and the floor check weigh the archives they package the same
      way, before they unpack them.

Exit 0 = proven, 1 = a crate fails, 2 = usage error or unreadable input.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import multiprocessing
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tarfile
import zlib
from concurrent.futures import ProcessPoolExecutor
from contextlib import nullcontext
from functools import partial

try:
    import tomllib
except ModuleNotFoundError:  # pragma: no cover - exercised only on Python < 3.11
    import tomli as tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
MANIFEST = pathlib.Path("ci") / "standalone-workspace-only.toml"
# .cargo/config.toml [env] of the workspace; mirrored, never read from the
# package (a downloader has no repository config).
MIRRORED_MIN_STACK = "8388608"
DOC_TARGET = "doc"


class UsageError(Exception):
    pass


# ---------------------------------------------------------------------------
# Inputs
# ---------------------------------------------------------------------------


def release_crates(root: pathlib.Path) -> list[str]:
    script = root / "scripts" / "release-rust-crates.sh"
    out = subprocess.run([str(script)], check=True, capture_output=True, text=True).stdout
    return [line.strip() for line in out.splitlines() if line.strip()]


def crate_dirs(root: pathlib.Path) -> dict[str, pathlib.Path]:
    out = subprocess.run(
        [cargo(), "metadata", "--no-deps", "--format-version", "1"],
        cwd=root,
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    meta = json.loads(out)
    return {pkg["name"]: pathlib.Path(pkg["manifest_path"]).parent for pkg in meta["packages"]}


def load_manifest(root: pathlib.Path) -> dict:
    path = root / MANIFEST
    try:
        data = tomllib.loads(path.read_text())
    except (OSError, tomllib.TOMLDecodeError) as err:
        raise UsageError(f"cannot read {MANIFEST}: {err}") from err
    crates = data.get("crates") or {}
    for name, entry in crates.items():
        for key in ("excluded", "workspace_only", "guard_allow"):
            for item in entry.get(key) or []:
                if not str(item.get("reason", "")).strip():
                    raise UsageError(f"{MANIFEST}: {name}.{key} entry {item} has no reason")
        for item in entry.get("workspace_only") or []:
            names = [*(item.get("modules") or []), *(item.get("tests") or [])]
            if not item.get("target") or not names or not all(isinstance(n, str) and n for n in names):
                raise UsageError(
                    f"{MANIFEST}: {name}.workspace_only entry for {item.get('target')!r} needs a target "
                    "and at least one module or test name"
                )
    return crates


def standalone_tests(manifest: dict) -> dict:
    meta = ((manifest.get("package") or {}).get("metadata") or {}).get("meerkat") or {}
    return meta.get("standalone-tests") or {}


def standalone_features(manifest: dict) -> list[str]:
    return list(standalone_tests(manifest).get("features") or [])


def standalone_min_stack(manifest: dict) -> int | None:
    value = standalone_tests(manifest).get("min-stack")
    return int(value) if value is not None else None


WORKSPACE_TESTS = "workspace-tests"


def test_command(manifest: dict) -> str | None:
    """The command a consumer runs in the published package, as the crate's
    README.md prints it; None when plain `cargo test` is the whole story."""
    features = standalone_features(manifest)
    stack = standalone_min_stack(manifest)
    if not features and stack is None:
        return None
    command = "cargo test" + (f" --features {','.join(features)}" if features else "")
    return f"RUST_MIN_STACK={stack} {command}" if stack is not None else command


def published_test_contract_failures(crate: str, manifest: dict, package_root: pathlib.Path, packaged: set[str]) -> list[str]:
    """The published test contract: the declared feature set exists and never
    turns on `workspace-tests`, which only the workspace's own test builds
    pass; and README.md, which the package carries, prints the exact test
    command."""
    failures = []
    features = (manifest.get("features") or {})
    for feature in standalone_features(manifest):
        if feature == WORKSPACE_TESTS:
            failures.append(f"{crate}: standalone-tests features must not include {WORKSPACE_TESTS}")
        elif feature not in features:
            failures.append(f"{crate}: standalone-tests feature {feature} is not declared in [features]")
    command = test_command(manifest)
    if command is not None:
        readme = package_root / "README.md"
        if "README.md" not in packaged:
            failures.append(f"{crate}: README.md must ship with the package and print `{command}`")
        elif command not in readme.read_text():
            failures.append(f"{crate}: README.md must print the standalone test command `{command}`")
    return failures


def cargo() -> str:
    return os.environ.get("CARGO_BIN", "cargo")


def bazel_unit_test_features(build_text: str, target: str) -> list[str] | None:
    """The crate_features of the generated `rust_test` named `target` in a
    BUILD.bazel, or None when there is no such target."""
    rule = re.search(r'\nrust_test\(\n    name = "' + re.escape(target) + r'",\n(.*?)\n\)\n', build_text, re.S)
    if rule is None:
        return None
    features = re.search(r'\n    crate_features = \[\n(.*?)\n    \]', rule.group(1), re.S)
    return re.findall(r'"([^"]+)"', features.group(1)) if features else []


def test_features(manifest: dict) -> list[str]:
    """The features every workspace test build of the crate passes: its
    declared standalone-test features, then `workspace-tests` when it declares
    that feature (scripts/ci-products.mjs testFeaturesOf)."""
    declared = list(dict.fromkeys(standalone_features(manifest)))
    if WORKSPACE_TESTS in (manifest.get("features") or {}):
        declared.append(WORKSPACE_TESTS)
    return declared


def bazel_workspace_tests_failures(crate: str, manifest: dict, package_root: pathlib.Path) -> list[str]:
    """A crate's Bazel unit-test target turns on every test feature of the
    crate (scripts/generate-bazel-rust-builds.mjs adds them to its feature
    union), or the Bazel lanes silently drop the tests they gate."""
    wanted = test_features(manifest)
    if not wanted:
        return []
    target = f"{crate.replace('-', '_')}_unit_test"
    try:
        build_text = (package_root / "BUILD.bazel").read_text()
    except OSError as err:
        return [f"{crate}: has test features but its BUILD.bazel cannot be read: {err}"]
    features = bazel_unit_test_features(build_text, target)
    if features is None:
        return [f"{crate}: has test features but BUILD.bazel has no {target}"]
    missing = [feature for feature in wanted if feature not in features]
    if missing:
        return [f"{crate}: BUILD.bazel {target} does not enable {', '.join(missing)}; run make buildbuddy-generate"]
    return []


CANARY_ENV = "MEERKAT_WORKSPACE_TEST_FEATURES"
# The canary in any whitespace layout (rustfmt splits a long cfg over lines):
# `#[cfg(...)]` (no `]` inside) on a module whose generic function asserts on
# the variable in an inline const, and a `#[used]` static that instantiates
# that function. A generic function's inline const is evaluated only where
# the function is instantiated, which only code generation does: a test
# binary trips the canary, `cargo check`, clippy and an editor's check run do
# not. A plain `const _` assert would trip all of them.
CANARY = re.compile(
    r'#\[cfg\((?P<cfg>[^\]]*)\)\]\s*'
    r'mod test_features_canary \{\s*'
    r'fn require<T>\(\) \{\s*'
    r'const \{\s*'
    r'let _ = size_of::<T>\(\);\s*'
    r'assert!\(\s*'
    r'option_env!\("' + CANARY_ENV + r'"\)\.is_none\(\),\s*'
    r'"(?P<message>(?:[^"\\]|\\.)*)"\s*,?\s*'
    r'\);\s*'
    r'\}\s*'
    r'\}\s*'
    r'#\[used\]\s*'
    r'static REQUIRE: fn\(\) = require::<\(\)>;\s*'
    r'\}',
    re.S,
)


def rust_string_value(literal: str) -> str:
    """A Rust string literal's text as the compiler reads it, for the escapes
    a canary message uses: a backslash at the end of a line drops the line
    break and the next line's leading whitespace, and `\\"` and `\\\\` stand
    for the character."""
    text = re.sub(r"\\\n\s*", "", literal)
    return re.sub(r'\\(["\\])', r"\1", text)


def canary_features(cfg: str) -> list[str] | None:
    """The features a canary's cfg, `all(test, not(PREDICATE))`, requires,
    where PREDICATE is `feature = "x"` or `all(feature = "x", ...)`; None for
    any other cfg. Whitespace is ignored."""
    compact = re.sub(r"\s+", "", cfg)
    whole = re.fullmatch(r'all\(test,not\((?P<predicate>.*)\)\)', compact)
    if not whole:
        return None
    predicate = whole.group("predicate")
    one = re.fullmatch(r'feature="([^"]+)"', predicate)
    if one:
        return [one.group(1)]
    many = re.fullmatch(r'all\((feature="[^"]+"(?:,feature="[^"]+")+),?\)', predicate)
    if many:
        return re.findall(r'feature="([^"]+)"', many.group(1))
    return None


def canary_failures(crate: str, manifest: dict, package_root: pathlib.Path) -> list[str]:
    """A crate with test features carries exactly one test-feature canary in
    its lib.rs, over exactly those features, whose message names the command
    to run (`cargo test -p <crate> --features <them>`): in the repository
    (.cargo/config.toml [env] sets the variable) a test build without them
    fails to compile instead of compiling the tests they gate out. A crate
    without test features carries none."""
    wanted = test_features(manifest)
    try:
        text = (package_root / "src" / "lib.rs").read_text()
    except OSError as err:
        return [f"{crate}: has test features but its src/lib.rs cannot be read: {err}"] if wanted else []
    found = list(CANARY.finditer(text))
    reads = text.count(f'option_env!("{CANARY_ENV}")')
    if not wanted:
        return [f"{crate}: has no test features but its lib.rs carries a test-feature canary"] if reads else []
    if len(found) != 1 or reads != 1:
        return [
            f"{crate}: lib.rs must carry exactly one test-feature canary (a cfg(all(test, not(...))) "
            f"test_features_canary module asserting on {CANARY_ENV} in a generic function's inline const, "
            "and the #[used] static that instantiates it)"
        ]
    features = canary_features(found[0].group("cfg"))
    if features is None or sorted(features) != sorted(wanted):
        return [f"{crate}: the lib.rs canary requires {features}, not the crate's test features {wanted}"]
    command = f"cargo test -p {crate} --features {','.join(wanted)}"
    if f"`{command}`" not in rust_string_value(found[0].group("message")):
        return [f"{crate}: the lib.rs canary message must name `{command}`"]
    return []


def self_dev_dependency_failures(crate: str, manifest: dict) -> list[str]:
    """No crate dev-depends on itself: the workspace's test commands pass its
    test features, and a self edge would make its lib test wait for its own
    library (and swallow `--features <crate>/<feature>` in non-test builds)."""
    tables = [manifest.get("dev-dependencies") or {}]
    for target in (manifest.get("target") or {}).values():
        tables.append((target or {}).get("dev-dependencies") or {})
    failures = []
    for table in tables:
        for key, spec in table.items():
            name = spec.get("package", key) if isinstance(spec, dict) else key
            if name == crate or (isinstance(spec, dict) and spec.get("path") == "."):
                failures.append(
                    f"{crate}: dev-depends on itself ({key}); the workspace's test commands pass its test features "
                    "(scripts/core-workspace-args.mjs --tests)"
                )
    return failures


def toolchain(root: pathlib.Path) -> str | None:
    path = root / "rust-toolchain.toml"
    if not path.exists():
        return None
    return ((tomllib.loads(path.read_text()).get("toolchain") or {}).get("channel")) or None


# ---------------------------------------------------------------------------
# Guard (static)
# ---------------------------------------------------------------------------

INCLUDE_MACRO = re.compile(r'\b(include_str|include_bytes|include)!\s*\(\s*"([^"]+)"')
INCLUDE_FROM_MANIFEST = re.compile(
    r'\b(include_str|include_bytes|include)!\s*\(\s*concat!\s*\(\s*env!\s*\(\s*"CARGO_MANIFEST_DIR"\s*\)\s*,\s*"([^"]+)"'
)
PATH_ATTR = re.compile(r'#\[\s*path\s*=\s*"([^"]+)"\s*\]')
MANIFEST_DIR = re.compile(r'CARGO_MANIFEST_DIR')
# A same-file string constant: a statement that joins CARGO_MANIFEST_DIR with
# the constant's name walks wherever the constant's literal does.
STR_CONST = re.compile(r'\b(?:const|static)\s+([A-Za-z_][A-Za-z0-9_]*)\s*:\s*&\s*(?:\'static\s+)?str\s*=\s*"([^"\\]*)"\s*;')
ROOT_HELPER = re.compile(r'\bfn\s+(workspace_root|repo_root|repository_root)\s*\(')
SKIP_MISSING = re.compile(r'"Skipping[^"]*\b(missing|not found|not built)\b', re.IGNORECASE)
STATEMENT_WINDOW = 400


def packaged_files(root: pathlib.Path, crate: str) -> list[str]:
    proc = subprocess.run(
        [cargo(), "package", "--list", "-p", crate, "--allow-dirty"],
        cwd=root,
        capture_output=True,
        text=True,
    )
    if proc.returncode != 0:
        raise UsageError(f"cargo package --list -p {crate} failed:\n{proc.stderr.strip()}")
    return [line.strip() for line in proc.stdout.splitlines() if line.strip()]


def strip_comments(text: str) -> str:
    """Blank Rust comments (keeping newlines, so line numbers hold) and keep
    string literals, so a pattern quoted in documentation is not a finding."""
    out: list[str] = []
    i, n = 0, len(text)
    while i < n:
        c = text[i]
        if text.startswith("//", i):
            end = text.find("\n", i)
            end = n if end < 0 else end
            out.append(" " * (end - i))
            i = end
        elif text.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            out.append("".join(ch if ch == "\n" else " " for ch in text[i:j]))
            i = j
        elif (c == "r" or text.startswith("br", i)) and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            j = i + (2 if text.startswith("br", i) else 1)
            hashes = 0
            while j < n and text[j] == "#":
                hashes, j = hashes + 1, j + 1
            if j < n and text[j] == '"':
                close = '"' + "#" * hashes
                end = text.find(close, j + 1)
                end = n if end < 0 else end + len(close)
                out.append(text[i:end])
                i = end
            else:
                out.append(c)
                i += 1
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            out.append(text[i : j + 1])
            i = j + 1
        elif c == "'" and i + 2 < n and (text[i + 2] == "'" or text[i + 1] == "\\"):
            end = text.find("'", i + 2)
            end = n if end < 0 else end + 1
            out.append(text[i:end])
            i = end
        else:
            out.append(c)
            i += 1
    return "".join(out)


CFG_ATTR = re.compile(r"#\s*(!?)\s*\[\s*cfg\s*\(")
CFG_TOKEN = re.compile(r'\s*(?:([A-Za-z_][A-Za-z0-9_]*)|("(?:[^"\\]|\\.)*")|([(),=]))')
ATTR_OPEN = re.compile(r"\s*#\s*!?\s*\[")
ITEM_START = re.compile(
    r"(?:pub\s*(?:\([^)]*\))?\s+)?(?:(?:async|unsafe|const|extern(?:\s+\"[^\"]*\")?)\s+)*"
    r"(?:(?:fn|mod|impl|struct|enum|union|trait|use|type|static|const|crate)\b|macro_rules\s*!)"
)


def cfg_requires(predicate: str, feature: str) -> bool:
    """Whether a `cfg(...)` predicate holds only with `feature` on: the feature
    itself, an all() with such a member, an any() whose members all need it.
    not(), other names and anything unparsed do not need it."""
    tokens: list[str] = []
    pos = 0
    while predicate[pos:].strip():
        match = CFG_TOKEN.match(predicate, pos)
        if not match:
            return False
        tokens.append(match.group(1) or match.group(2) or match.group(3))
        pos = match.end()

    def parse(i: int) -> tuple[bool, int]:
        name = tokens[i]
        if not (name[0].isalpha() or name[0] == "_"):
            raise ValueError(name)
        i += 1
        if i < len(tokens) and tokens[i] == "=":
            value = tokens[i + 1]
            if not value.startswith('"'):
                raise ValueError(value)
            return name == "feature" and value[1:-1] == feature, i + 2
        if i < len(tokens) and tokens[i] == "(":
            i += 1
            members: list[bool] = []
            while tokens[i] != ")":
                needs, i = parse(i)
                members.append(needs)
                if tokens[i] == ",":
                    i += 1
            if name == "all":
                return any(members), i + 1
            if name == "any":
                return bool(members) and all(members), i + 1
            return False, i + 1
        return False, i

    try:
        needs, end = parse(0)
    except (ValueError, IndexError):
        return False
    return needs and end == len(tokens)


def skip_literal(text: str, i: int) -> int | None:
    """The index after the string, raw string or char literal that starts at
    `i`, or None when none starts there (a lifetime is not a literal)."""
    n, c = len(text), text[i]
    if c in "rb" and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
        j = i + 2 if text.startswith("br", i) else i + 1
        if text[j - 1] == "r":
            hashes = 0
            while j < n and text[j] == "#":
                hashes, j = hashes + 1, j + 1
            if j < n and text[j] == '"':
                end = text.find('"' + "#" * hashes, j + 1)
                return n if end < 0 else end + 1 + hashes
            return None
        return skip_literal(text, j) if j < n and text[j] in "\"'" else None
    if c == '"':
        j = i + 1
        while j < n and text[j] != '"':
            j += 2 if text[j] == "\\" else 1
        return min(j + 1, n)
    if c == "'" and i + 2 < n and text[i + 1] == "\\":
        end = text.find("'", i + 3)
        return n if end < 0 else end + 1
    if c == "'" and i + 2 < n and text[i + 2] == "'":
        return i + 3
    return None


def matching_close(text: str, i: int) -> int | None:
    """The index of the bracket that closes the one at `i`, skipping literals."""
    depth, n = 0, len(text)
    while i < n:
        end = skip_literal(text, i)
        if end is not None:
            i = end
            continue
        if text[i] in "([{":
            depth += 1
        elif text[i] in ")]}":
            depth -= 1
            if depth == 0:
                return i
        i += 1
    return None


def skip_attributes(text: str, i: int) -> int:
    """The index of the first code after the whitespace and attributes at `i`."""
    while match := ATTR_OPEN.match(text, i):
        close = matching_close(text, match.end() - 1)
        if close is None:
            return len(text)
        i = close + 1
    while i < len(text) and text[i].isspace():
        i += 1
    return i


def item_end(text: str, i: int) -> int | None:
    """The index after the item whose attributes end at `i`: its block or its
    `;`. None when the attributes carry a statement, an expression or anything
    else that is not an item, or when the item does not close."""
    i = skip_attributes(text, i)
    if not ITEM_START.match(text, i):
        return None
    depth, n = 0, len(text)
    while i < n:
        end = skip_literal(text, i)
        if end is not None:
            i = end
            continue
        c = text[i]
        if c == "{" and depth == 0:
            close = matching_close(text, i)
            return None if close is None else close + 1
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
            if depth < 0:
                return None
        elif c == ";" and depth == 0:
            return i + 1
        i += 1
    return None


def blank_compiled_out(text: str, feature: str = WORKSPACE_TESTS) -> str:
    """Blank (keeping newlines, so line numbers hold) the code a cfg that needs
    `feature` compiles out: the whole file when its leading inner attribute
    needs it, and each item (fn, mod, impl, use, ...) whose outer attribute
    needs it. The package never turns `workspace-tests` on, so that code never
    builds there. A cfg on a statement or an expression keeps its code, so a
    misread extent can only keep code in the scan, never hide it."""
    out = list(text)
    pos = 0
    while match := CFG_ATTR.search(text, pos):
        close = matching_close(text, match.end() - 1)
        attr = re.compile(r"\s*\]").match(text, close + 1) if close is not None else None
        if attr is None:
            pos = match.end()
            continue
        pos = attr.end()
        if not cfg_requires(text[match.end() : close], feature):
            continue
        if match.group(1):
            if skip_attributes(text, 0) >= pos:
                return "".join(ch if ch == "\n" else " " for ch in text)
            continue
        end = item_end(text, pos)
        if end is None:
            continue
        for k in range(match.start(), end):
            if out[k] != "\n":
                out[k] = " "
        pos = end
    return "".join(out)


def ships(packaged: set[str], base: str, literal: str) -> bool:
    """Whether a path a source file names (relative to `base`, a package-relative
    directory) is a file the package ships. Normalised lexically: cargo package
    copies a symlink's target, so the link's place in the package is what counts."""
    joined = os.path.normpath(os.path.join(base, literal))
    return not joined.startswith("..") and joined in packaged


def scan_source(packaged: set[str], relative: str, text: str) -> list[tuple[str, int, str]]:
    """Return (kind, line, excerpt) for every guard finding in one packaged
    file, given with its comments stripped. Code the package compiles out is
    not scanned (see blank_compiled_out)."""
    text = blank_compiled_out(text)
    findings: list[tuple[str, int, str]] = []
    base = os.path.dirname(relative)
    consts = {match.group(1): match.group(2) for match in STR_CONST.finditer(text)}

    def line_of(offset: int) -> int:
        return text.count("\n", 0, offset) + 1

    for match in INCLUDE_MACRO.finditer(text):
        if not ships(packaged, base, match.group(2)):
            findings.append(("include-escape", line_of(match.start()), match.group(0)))
    for match in INCLUDE_FROM_MANIFEST.finditer(text):
        if not ships(packaged, "", match.group(2).lstrip("/")):
            findings.append(("include-escape", line_of(match.start()), match.group(0)))
    for match in PATH_ATTR.finditer(text):
        if not ships(packaged, base, match.group(1)):
            findings.append(("path-escape", line_of(match.start()), match.group(0)))
    for match in MANIFEST_DIR.finditer(text):
        window = text[match.start() : match.start() + STATEMENT_WINDOW]
        statement = window.split(";", 1)[0]
        named = [literal for name, literal in consts.items() if re.search(rf"\b{re.escape(name)}\b", statement)]
        if (".parent()" in statement or '".."' in statement or '"../' in statement
                or any(literal == ".." or literal.startswith("../") or "/../" in literal for literal in named)):
            findings.append(("manifest-dir-walk", line_of(match.start()), statement.strip()[:120]))
    for match in ROOT_HELPER.finditer(text):
        findings.append(("root-helper", line_of(match.start()), match.group(0)))
    for match in SKIP_MISSING.finditer(text):
        findings.append(("skip-when-missing", line_of(match.start()), match.group(0)))
    return findings


# ---------------------------------------------------------------------------
# Workspace-only gates (static)
# ---------------------------------------------------------------------------

# The reference configuration the gate rows decide cfg predicates under: the
# census host with the crate's default and declared test features. A name
# outside these tables is unknown, and a predicate that depends on it is
# undecided (the census, which builds, stays the judge of those tests).
GATE_CFG_FLAGS = {"unix": True, "windows": False, "debug_assertions": True, "miri": False, "loom": False}
GATE_CFG_VALUES = {
    "target_os": "linux",
    "target_family": "unix",
    "target_arch": "x86_64",
    "target_pointer_width": "64",
    "target_env": "gnu",
}
GATE_ATTR_OPEN = re.compile(r"\s*#\s*(!?)\s*\[")
GATE_CFG_HEAD = re.compile(r"\s*cfg\s*\(")
GATE_PATH_HEAD = re.compile(r'\s*path\s*=\s*"([^"]+)"\s*$')
GATE_TEST_ATTR = re.compile(r"\s*(?:[A-Za-z_][A-Za-z0-9_]*\s*::\s*)*test\b")
GATE_VISIBILITY = r"(?:pub\s*(?:\([^)]*\))?\s+)?"
GATE_MOD_HEAD = re.compile(GATE_VISIBILITY + r"mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*([;{])")
GATE_FN_HEAD = re.compile(
    GATE_VISIBILITY + r"(?:(?:async|unsafe|const|extern(?:\s+\"[^\"]*\")?)\s+)*fn\s+([A-Za-z_][A-Za-z0-9_]*)"
)
LIB_TARGET = "src/lib.rs"


def cfg_value(predicate: str, features: set[str], test: bool = True) -> bool | None:
    """True, False or None (undecided) for a `cfg(...)` predicate under the
    reference configuration, with exactly `features` on and `test` as given."""
    tokens: list[str] = []
    pos = 0
    while predicate[pos:].strip():
        match = CFG_TOKEN.match(predicate, pos)
        if not match:
            return None
        tokens.append(match.group(1) or match.group(2) or match.group(3))
        pos = match.end()

    def parse(i: int) -> tuple[bool | None, int]:
        name = tokens[i]
        if not (name[0].isalpha() or name[0] == "_"):
            raise ValueError(name)
        i += 1
        if i < len(tokens) and tokens[i] == "=":
            value = tokens[i + 1]
            if not value.startswith('"'):
                raise ValueError(value)
            if name == "feature":
                return value[1:-1] in features, i + 2
            if name in GATE_CFG_VALUES:
                return GATE_CFG_VALUES[name] == value[1:-1], i + 2
            return None, i + 2
        if i < len(tokens) and tokens[i] == "(":
            i += 1
            members: list[bool | None] = []
            while tokens[i] != ")":
                member, i = parse(i)
                members.append(member)
                if tokens[i] == ",":
                    i += 1
            i += 1
            if name == "all":
                return cfg_all(members), i
            if name == "any":
                if any(member is True for member in members):
                    return True, i
                return (None if any(member is None for member in members) else False), i
            if name == "not" and len(members) == 1:
                return (None if members[0] is None else not members[0]), i
            return None, i
        if name == "test":
            return test, i
        return GATE_CFG_FLAGS.get(name), i

    try:
        value, end = parse(0)
    except (ValueError, IndexError):
        return None
    return value if end == len(tokens) else None


def cfg_all(values: list[bool | None]) -> bool | None:
    """The value of predicates that must all hold."""
    if any(value is False for value in values):
        return False
    return None if any(value is None for value in values) else True


def feature_closure(manifest: dict, names: list[str]) -> set[str]:
    """The crate's own features that `names` turn on (through [features])."""
    table = manifest.get("features") or {}
    on: set[str] = set()
    todo = list(names)
    while todo:
        name = todo.pop()
        if name in on or name not in table:
            continue
        on.add(name)
        todo += [member for member in table[name] if ":" not in member and "/" not in member]
    return on


class LibTests:
    """The `#[test]`-attributed functions of a crate's lib target, read from
    its sources: each with its test name (module path and function), the cfg
    predicates on it and on the modules and files around it, and its place.
    Also every `cfg` attribute that needs `workspace-tests`, with the
    predicates around it. A test a macro expands to is not seen."""

    def __init__(self, package_root: pathlib.Path):
        self.package_root = package_root
        self.tests: list[tuple[str, list[str], str]] = []
        self.gates: list[tuple[list[str], str]] = []
        self.problems: list[str] = []
        lib = package_root / LIB_TARGET
        self.read_file(lib, [], lib.parent, [])

    def place(self, path: pathlib.Path, text: str, offset: int) -> str:
        return f"{path.relative_to(self.package_root)}:{text.count(chr(10), 0, offset) + 1}"

    def read_file(self, path: pathlib.Path, mod_path: list[str], child_dir: pathlib.Path, cfgs: list[str]) -> None:
        try:
            text = strip_comments(path.read_text(errors="replace"))
        except OSError as err:
            self.problems.append(f"{path.relative_to(self.package_root)}: cannot be read: {err}")
            return
        cfgs = list(cfgs)
        i = 0
        # Leading inner attributes: `#![cfg(...)]` gates the whole file.
        while match := GATE_ATTR_OPEN.match(text, i):
            close = matching_close(text, match.end() - 1)
            if close is None or not match.group(1):
                break
            body = text[match.end() : close]
            head = GATE_CFG_HEAD.match(body)
            if head and ")" in body:
                cfgs.append(body[head.end() : body.rindex(")")])
            i = close + 1
        self.read_scope(text, i, len(text), mod_path, path, child_dir, path.parent, cfgs)

    def read_gates(self, text: str, start: int, end: int, path: pathlib.Path, cfgs: list[str]) -> None:
        """Record the `workspace-tests` gates in text[start:end], an extent
        that holds no module of its own."""
        pos = start
        while (match := CFG_ATTR.search(text, pos)) and match.start() < end:
            close = matching_close(text, match.end() - 1)
            if close is None:
                return
            pos = close + 1
            predicate = text[match.end() : close]
            if cfg_requires(predicate, WORKSPACE_TESTS):
                self.gates.append(([*cfgs, predicate], self.place(path, text, match.start())))

    def read_scope(self, text: str, i: int, end: int, mod_path: list[str], path: pathlib.Path,
                   child_dir: pathlib.Path, attr_dir: pathlib.Path, cfgs: list[str]) -> None:
        """Read the items of text[i:end]. `child_dir` holds the files of the
        modules declared here; `attr_dir` is what a `#[path]` here is relative
        to (the file's directory, or `child_dir` inside an inline module)."""
        while i < end:
            attrs: list[tuple[int, str]] = []
            while (match := GATE_ATTR_OPEN.match(text, i)) and match.start() < end:
                close = matching_close(text, match.end() - 1)
                if close is None:
                    return
                attrs.append((match.end(), text[match.end() : close]))
                i = close + 1
            while i < end and (text[i].isspace() or text[i] == ";"):
                i += 1
            # The predicates on the item: its own cfg attributes hold together
            # with those around it.
            item_cfgs = list(cfgs)
            own: list[tuple[int, str]] = []
            path_attr = None
            is_test = False
            for offset, attr in attrs:
                head = GATE_CFG_HEAD.match(attr)
                if head and ")" in attr:
                    predicate = attr[head.end() : attr.rindex(")")]
                    item_cfgs.append(predicate)
                    own.append((offset, predicate))
                found = GATE_PATH_HEAD.match(attr)
                if found:
                    path_attr = found.group(1)
                if GATE_TEST_ATTR.match(attr):
                    is_test = True
            for offset, predicate in own:
                if cfg_requires(predicate, WORKSPACE_TESTS):
                    self.gates.append((item_cfgs, self.place(path, text, offset)))
            if i >= end:
                return
            if text[i] == "#":
                continue
            mod = GATE_MOD_HEAD.match(text, i)
            if mod and mod.group(2) == "{":
                close = matching_close(text, mod.end() - 1)
                if close is None:
                    return
                inline_dir = child_dir / mod.group(1)
                self.read_scope(text, mod.end(), close, [*mod_path, mod.group(1)], path, inline_dir, inline_dir, item_cfgs)
                i = close + 1
                continue
            if mod:
                name = mod.group(1)
                if path_attr is not None:
                    # A file a `#[path]` names owns its directory, as a mod.rs does.
                    target = attr_dir / path_attr
                    candidates = [(target, target.parent)]
                else:
                    candidates = [(child_dir / f"{name}.rs", child_dir / name), (child_dir / name / "mod.rs", child_dir / name)]
                for target, children in candidates:
                    if target.exists():
                        self.read_file(target, [*mod_path, name], children, item_cfgs)
                        break
                else:
                    self.problems.append(f"{self.place(path, text, i)}: module {name} has no source file")
                i = mod.end()
                continue
            fn = GATE_FN_HEAD.match(text, i)
            if fn and is_test:
                self.tests.append(("::".join([*mod_path, fn.group(1)]), item_cfgs, self.place(path, text, i)))
            item_close = self.item_end(text, i, end)
            # A gate inside the item (on a statement, a field, a nested item)
            # is read with the item's predicates around it.
            self.read_gates(text, i, item_close, path, item_cfgs)
            i = item_close

    @staticmethod
    def item_end(text: str, i: int, end: int) -> int:
        """The index after the item that starts at `i`: its first block at
        depth 0, or its `;` at depth 0."""
        depth = 0
        while i < end:
            after = skip_literal(text, i)
            if after is not None:
                i = after
                continue
            c = text[i]
            if c == "{" and depth == 0:
                close = matching_close(text, i)
                return end if close is None else min(close + 1, end)
            if c in "([{":
                depth += 1
            elif c in ")]}":
                depth -= 1
                if depth < 0:
                    return end
            elif c == ";" and depth == 0:
                return i + 1
            i += 1
        return end


def workspace_only_gate_failures(crate: str, entry: dict, manifest: dict, package_root: pathlib.Path) -> list[str]:
    """The pull-request side of the census's parity: the lib tests the crate's
    `workspace-tests` feature gates are exactly the tests the manifest declares
    workspace-only for src/lib.rs, and the feature gates test code only.
      - a test the reference configuration builds only with `workspace-tests`
        is declared (by name, or under a declared module);
      - a declared test exists and is such a test; a declared module holds at
        least one, and no test that builds without the feature;
      - every `workspace-tests` gate is compiled out of a build that is not a
        test build, so the feature cannot change the library.
    A test whose other predicates the reference configuration cannot decide
    is neither required nor refused: the census builds it and judges."""
    rows = [item for item in entry.get("workspace_only") or [] if item.get("target") == LIB_TARGET]
    declares = WORKSPACE_TESTS in (manifest.get("features") or {})
    if not declares:
        return [f"{crate}: {MANIFEST} declares workspace-only tests but the crate has no {WORKSPACE_TESTS} feature"] if rows else []
    declared = standalone_features(manifest)
    without = feature_closure(manifest, ["default", *declared])
    with_feature = feature_closure(manifest, ["default", *declared, WORKSPACE_TESTS])
    lib = LibTests(package_root)
    failures = [f"{crate}: {problem}" for problem in lib.problems]
    gated: dict[str, str] = {}
    plain: dict[str, str] = {}
    absent: dict[str, str] = {}
    undecided: dict[str, str] = {}
    for name, cfgs, place in lib.tests:
        on = cfg_all([cfg_value(cfg, with_feature) for cfg in cfgs])
        off = cfg_all([cfg_value(cfg, without) for cfg in cfgs])
        if on is True and off is False:
            gated[name] = place
        elif on is True and off is True:
            plain[name] = place
        elif on is False:
            absent[name] = place
        else:
            undecided[name] = place
    tests = {test for item in rows for test in item.get("tests") or []}
    modules = {module for item in rows for module in item.get("modules") or []}

    def under(name: str) -> bool:
        return any(name.startswith(module + "::") for module in modules)

    for name in sorted(gated):
        if name not in tests and not under(name):
            failures.append(
                f"{crate}: {gated[name]}: test {name} is gated on {WORKSPACE_TESTS} but {MANIFEST} does not declare it "
                "workspace-only (name it there with the reason it needs the workspace)"
            )
    for name in sorted(tests):
        if name in gated or name in undecided:
            continue
        if name in plain:
            failures.append(f"{crate}: {plain[name]}: declared workspace-only test {name} is not gated on {WORKSPACE_TESTS}")
        elif name in absent:
            failures.append(f"{crate}: {absent[name]}: declared workspace-only test {name} is compiled out of the workspace's test build")
        else:
            failures.append(f"{crate}: declared workspace-only test {name} is not a test of {LIB_TARGET}")
    for module in sorted(modules):
        prefix = module + "::"
        if not any(name.startswith(prefix) for name in [*gated, *undecided]):
            failures.append(f"{crate}: declared workspace-only module {module} holds no test gated on {WORKSPACE_TESTS}")
        for name in sorted(name for name in plain if name.startswith(prefix)):
            failures.append(
                f"{crate}: {plain[name]}: declared workspace-only module {module} holds {name}, which is not gated on {WORKSPACE_TESTS}"
            )
    for cfgs, place in lib.gates:
        if cfg_all([cfg_value(cfg, with_feature, test=False) for cfg in cfgs]) is not False:
            failures.append(
                f"{crate}: {place}: a {WORKSPACE_TESTS} gate outside test code (the feature must not change the library: "
                "put the item under cfg(test))"
            )
    return failures


def _guard_crate(root: pathlib.Path, dirs: dict[str, pathlib.Path], manifest: dict, crate: str) -> list[str]:
    entry = manifest.get(crate) or {}
    package_root = dirs[crate]
    failures: list[str] = []
    cargo_manifest = tomllib.loads((package_root / "Cargo.toml").read_text())
    excludes = set((cargo_manifest.get("package") or {}).get("exclude") or [])
    declared = {item["path"] for item in entry.get("excluded") or []}
    for path in sorted(excludes - declared):
        failures.append(f"{crate}: [package] exclude {path} is not in {MANIFEST} excluded")
    for path in sorted(declared - excludes):
        failures.append(f"{crate}: {MANIFEST} excluded {path} is not in [package] exclude")
    for path in sorted(declared):
        if not (package_root / path).exists():
            failures.append(f"{crate}: excluded {path} does not exist")
    allowed = {(item["path"], item["kind"]) for item in entry.get("guard_allow") or []}
    used: set[tuple[str, str]] = set()
    packaged = set(packaged_files(root, crate))
    for relative in sorted(packaged):
        if not relative.endswith(".rs"):
            continue
        text = strip_comments((package_root / relative).read_text(errors="replace"))
        for kind, line, excerpt in scan_source(packaged, relative, text):
            if (relative, kind) in allowed:
                used.add((relative, kind))
                continue
            failures.append(f"{crate}: {relative}:{line}: {kind}: {excerpt}")
    for path, kind in sorted(allowed - used):
        failures.append(f"{crate}: guard_allow {path} {kind} matches nothing (stale entry)")
    failures.extend(published_test_contract_failures(crate, cargo_manifest, package_root, packaged))
    failures.extend(bazel_workspace_tests_failures(crate, cargo_manifest, package_root))
    failures.extend(canary_failures(crate, cargo_manifest, package_root))
    failures.extend(self_dev_dependency_failures(crate, cargo_manifest))
    failures.extend(workspace_only_gate_failures(crate, entry, cargo_manifest, package_root))
    return failures


def guard(root: pathlib.Path, crates: list[str]) -> int:
    manifest = load_manifest(root)
    dirs = crate_dirs(root)
    failures: list[str] = []
    check = partial(_guard_crate, root, dirs, manifest)
    workers = min(4, len(crates), os.cpu_count() or 1)
    # Spawn inherits this invocation's Cargo environment. A forkserver may
    # have started earlier. Ordered map keeps findings and errors in release order.
    with (ProcessPoolExecutor(max_workers=workers, mp_context=multiprocessing.get_context("spawn"))
          if workers > 1 else nullcontext()) as pool:
        results = pool.map(check, crates) if pool else map(check, crates)
        for crate, findings in zip(crates, results, strict=True):
            failures.extend(findings)
            print(f"  {crate:<36}{'FAIL' if findings else 'OK'}")
    for failure in failures:
        print(f"FAIL {failure}", file=sys.stderr)
    return 1 if failures else 0


# ---------------------------------------------------------------------------
# Census (build and run)
# ---------------------------------------------------------------------------

RUNNING = re.compile(r"^\s+Running (?:unittests )?(\S+) \(")
DOC_TESTS = re.compile(r"^\s+Doc-tests (\S+)")
LISTED = re.compile(r"^(.+): test$")


def parse_listing(output: str, package_dir: str = "") -> dict[str, set[str]]:
    """Map test target (source path, or "doc") to its test names.

    rustdoc names a doc test by its source path relative to the workspace
    root, which differs between the repository (`crates/<dir>/src/..`) and the
    unpacked package (`<name>-<version>/src/..`); `package_dir` is that prefix,
    stripped so both name the same test the same way."""
    names: dict[str, set[str]] = {}
    current: str | None = None
    prefix = package_dir.rstrip("/") + "/" if package_dir else ""
    for line in output.splitlines():
        running = RUNNING.match(line)
        if running:
            current = running.group(1)
            names.setdefault(current, set())
            continue
        if DOC_TESTS.match(line):
            current = DOC_TARGET
            names.setdefault(current, set())
            continue
        listed = LISTED.match(line)
        if listed and current is not None:
            name = listed.group(1)
            if current == DOC_TARGET and prefix and name.startswith(prefix):
                name = name[len(prefix) :]
            names[current].add(name)
    return names


def workspace_only_names(entry: dict, target: str, names: set[str]) -> set[str]:
    """The names in `target` the manifest declares workspace-only: each named
    test, and every test under each named module path."""
    out: set[str] = set()
    for item in entry.get("workspace_only") or []:
        if item.get("target") != target:
            continue
        out |= names & set(item.get("tests") or [])
        for module in item.get("modules") or []:
            prefix = module + "::"
            out |= {name for name in names if name.startswith(prefix)}
    return out


def stale_workspace_only(entry: dict, workspace: dict[str, set[str]]) -> list[str]:
    """Declared workspace-only names that no workspace test matches any more
    (renamed or removed): a stale declaration would hide nothing today but
    could hide a new test that takes the name."""
    problems: list[str] = []
    for item in entry.get("workspace_only") or []:
        target = item.get("target")
        names = workspace.get(target, set())
        for test in item.get("tests") or []:
            if test not in names:
                problems.append(f"{target}: declared workspace-only test {test} is not a workspace test")
        for module in item.get("modules") or []:
            if not any(name.startswith(module + "::") for name in names):
                problems.append(f"{target}: declared workspace-only module {module} holds no workspace test")
    return problems


def parity(entry: dict, workspace: dict[str, set[str]], standalone: dict[str, set[str]]) -> list[str]:
    """Differences between the standalone names and the workspace names the package keeps."""
    excluded_targets = {item["path"] for item in entry.get("excluded") or []}
    problems: list[str] = stale_workspace_only(entry, workspace)
    for target in sorted(set(workspace) | set(standalone)):
        expected = set() if target in excluded_targets else set(workspace.get(target, set()))
        expected -= workspace_only_names(entry, target, expected)
        got = standalone.get(target, set())
        for name in sorted(expected - got):
            problems.append(f"{target}: {name} runs in the workspace but not standalone")
        for name in sorted(got - expected):
            problems.append(f"{target}: {name} runs standalone but not in the workspace")
    return problems


# What a command's line is printed behind when it is passed through to the
# caller's own output: it marks the line as the command's, and no line of a
# command starts the way a workflow command does (`::`).
ECHO_PREFIX = "  | "


def run(cmd: list[str], cwd: pathlib.Path, env: dict[str, str], log: pathlib.Path,
        echo: bool = False) -> tuple[int, str]:
    """Run `cmd`, write its output (standard output and error, as one stream)
    and exit code to `log`, and return both. With `echo` each line is also
    printed as it arrives, behind ECHO_PREFIX: the same command, the same
    pipe, the same log and the same return, with the output visible while
    the command still runs."""
    if echo:
        lines = []
        with subprocess.Popen(cmd, cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                              text=True) as proc:
            for line in proc.stdout:
                lines.append(line)
                print(ECHO_PREFIX + line.rstrip("\n"), flush=True)
        code, output = proc.returncode, "".join(lines)
    else:
        proc = subprocess.run(cmd, cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        code, output = proc.returncode, proc.stdout
    log.write_text(f"$ {' '.join(cmd)}\n# cwd {cwd}\n{output}\n# rc {code}\n")
    return code, output


def build_env(stack: str, target_dir: pathlib.Path, rust_toolchain: str | None) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if k not in ("RUST_MIN_STACK", "CARGO_TARGET_DIR")}
    env["CARGO_TARGET_DIR"] = str(target_dir)
    env["CARGO_PROFILE_TEST_DEBUG"] = "0"
    env["CARGO_PROFILE_DEV_DEBUG"] = "0"
    env["CARGO_TERM_COLOR"] = "never"
    if rust_toolchain:
        env["RUSTUP_TOOLCHAIN"] = rust_toolchain
    if stack == "mirror":
        env["RUST_MIN_STACK"] = MIRRORED_MIN_STACK
    return env


# ---------------------------------------------------------------------------
# Package size (the registry's upload limit)
# ---------------------------------------------------------------------------

# The largest crate file crates.io accepts. The figure is the registry's own,
# from its refusal of an upload (HTTP 413): "max upload size is: 10485760".
REGISTRY_MAX_CRATE_BYTES = 10_485_760
# The largest crate file these checks accept: 9.5 MiB. Below the registry's
# limit, so the failure comes while the package can still be trimmed in an
# ordinary change, not at a release.
ALLOWED_MAX_CRATE_BYTES = 9_961_472
LARGEST_ENTRIES_SHOWN = 6


class OversizedPackage(Exception):
    """A packaged crate file is above ALLOWED_MAX_CRATE_BYTES; `problems` are
    package_size_problems' lines."""

    def __init__(self, problems: list[str]):
        super().__init__("\n".join(problems))
        self.problems = problems


def packaged_archives(package_dir: pathlib.Path, crates: list[str]) -> dict[str, pathlib.Path]:
    """The one crate file `cargo package` wrote into `package_dir` for each
    crate."""
    found: dict[str, pathlib.Path] = {}
    for name in crates:
        archives = sorted(package_dir.glob(f"{name}-[0-9]*.crate"))
        if len(archives) != 1:
            raise UsageError(f"expected one archive for {name} in {package_dir}, found {len(archives)}")
        found[name] = archives[0]
    return found


def largest_entries(archive: pathlib.Path) -> list[tuple[str, int, int]]:
    """The top-level directories and files of a package that weigh most in
    its crate file: (name, bytes unpacked, bytes compressed), heaviest
    compressed first. Each file is compressed on its own, so the compressed
    figures are approximate (a little above its share of the archive)."""
    totals: dict[str, list[int]] = {}
    with tarfile.open(archive, "r:gz") as bundle:
        for member in bundle:
            parts = pathlib.PurePosixPath(member.name).parts[1:]
            if not member.isfile() or not parts:
                continue
            total = totals.setdefault(f"{parts[0]}/" if len(parts) > 1 else parts[0], [0, 0])
            total[0] += member.size
            total[1] += len(zlib.compress(bundle.extractfile(member).read(), 6))
    ranked = sorted(totals.items(), key=lambda item: (-item[1][1], item[0]))
    return [(name, unpacked, packed) for name, (unpacked, packed) in ranked[:LARGEST_ENTRIES_SHOWN]]


def package_size_problems(archives: dict[str, pathlib.Path]) -> list[str]:
    """Why crates.io would refuse, or soon refuse, a crate file for its size:
    for each one above ALLOWED_MAX_CRATE_BYTES a line with the crate, its
    size and both limits, then the heaviest top-level entries of its package
    (what to trim). Empty when every crate file fits."""
    problems: list[str] = []
    for crate, archive in archives.items():
        size = archive.stat().st_size
        if size <= ALLOWED_MAX_CRATE_BYTES:
            continue
        problems.append(
            f"{crate}: {archive.name} is {size} bytes, {size - ALLOWED_MAX_CRATE_BYTES} above the allowed maximum of "
            f"{ALLOWED_MAX_CRATE_BYTES} bytes ({ALLOWED_MAX_CRATE_BYTES / 1048576:g} MiB); crates.io refuses a crate "
            f"file above {REGISTRY_MAX_CRATE_BYTES} bytes ({REGISTRY_MAX_CRATE_BYTES / 1048576:g} MiB). Trim the "
            f"package ([package] exclude in the crate's Cargo.toml). Its heaviest top-level entries:"
        )
        problems += [f"    {name:<24} about {packed} bytes compressed, {unpacked} unpacked"
                     for name, unpacked, packed in largest_entries(archive)]
    return problems


def print_size_problems(problems: list[str]) -> None:
    """package_size_problems' lines on stderr: FAIL before each crate's line,
    its entries below it."""
    for problem in problems:
        print(problem if problem.startswith(" ") else f"FAIL {problem}", file=sys.stderr)


def package_size(root: pathlib.Path, product_name: str, package_dir: pathlib.Path) -> int:
    order = load_product(root, product_name).get("publish_order")
    if not isinstance(order, list) or not order:
        print(f"{product_name} publishes no crate: no package to weigh")
        return 0
    archives = packaged_archives(package_dir, order)
    for crate, archive in archives.items():
        print(f"  {crate:<36}{archive.stat().st_size} bytes "
              f"(allowed {ALLOWED_MAX_CRATE_BYTES}, registry limit {REGISTRY_MAX_CRATE_BYTES})")
    problems = package_size_problems(archives)
    print_size_problems(problems)
    return 1 if problems else 0


def package_and_unpack(root: pathlib.Path, crates: list[str], all_crates: list[str], dirs: dict[str, pathlib.Path],
                       out: pathlib.Path, allow_dirty: bool, env: dict[str, str]) -> dict[str, pathlib.Path]:
    """Package `crates` and unpack their archives into out/ws. Raises
    OversizedPackage, before anything is unpacked, when a crate file is above
    the allowed size."""
    patch = out / "package-patch.toml"
    patch.write_text(
        "[patch.crates-io]\n"
        + "".join(f'{name} = {{ path = "{dirs[name]}" }}\n' for name in all_crates)
    )
    cmd = [cargo(), "package", "--no-verify", "--config", str(patch)]
    if allow_dirty:
        cmd.append("--allow-dirty")
    for name in crates:
        cmd += ["-p", name]
    rc, output = run(cmd, root, env, out / "package.log")
    if rc != 0:
        raise UsageError(f"cargo package failed (see {out / 'package.log'})")
    version = None
    archives = packaged_archives(pathlib.Path(env["CARGO_TARGET_DIR"]) / "package", crates)
    problems = package_size_problems(archives)
    if problems:
        raise OversizedPackage(problems)
    ws = out / "ws"
    ws.mkdir()
    unpacked: dict[str, pathlib.Path] = {}
    for name, archive in archives.items():
        with tarfile.open(archive, "r:gz") as bundle:
            bundle.extractall(ws, filter="data") if hasattr(tarfile, "data_filter") else bundle.extractall(ws)
        unpacked[name] = ws / archive.name[: -len(".crate")]
        version = version or archive.name[len(name) + 1 : -len(".crate")]
    members = "".join(f'    "{path.name}",\n' for path in unpacked.values())
    patches = "".join(f'{name} = {{ path = "{path.name}" }}\n' for name, path in unpacked.items())
    (ws / "Cargo.toml").write_text(
        f'[workspace]\nresolver = "2"\nmembers = [\n{members}]\n\n[patch.crates-io]\n{patches}'
    )
    shutil.copyfile(root / "Cargo.lock", ws / "Cargo.lock")
    return unpacked


def cargo_config_above(path: pathlib.Path) -> pathlib.Path | None:
    """The first Cargo configuration file Cargo would read for a build run in
    `path` from the directories above it (`.cargo/config.toml` or
    `.cargo/config` of `path` or an ancestor), or None. The user's own
    $CARGO_HOME configuration is not one: a downloader has that too."""
    home = pathlib.Path(os.environ.get("CARGO_HOME") or pathlib.Path.home() / ".cargo").resolve()
    own = {home / "config.toml", home / "config"}
    for directory in [path, *path.parents]:
        for name in ("config.toml", "config"):
            candidate = directory / ".cargo" / name
            if candidate.is_file() and candidate.resolve() not in own:
                return candidate
    return None


# The census of one crate is four commands, in this order. `census --phase`
# runs one of them for one crate and writes what the crate's row needs from it
# to OUT/parts/<crate>.<phase>.json; the last phase reads the parts back and
# writes the census.json the unphased census of that crate writes. A workflow
# job that runs each phase as a step of its own keeps the finished phases'
# parts and logs when a later phase loses its runner.
CENSUS_PHASES = ("naive-build", "test", "list-standalone", "list-workspace")
# Before its commands the census packages and unpacks the release crates. A
# phased census does that as a step of its own, which runs no command of the
# check: the step record then says whether a lost runner was packaging or
# building, and what the step leaves (the unpacked workspace on disk, and in
# its part the name of the crate's unpacked directory) is all the commands
# take from it.
CENSUS_PACKAGING = "package"
# The steps of a phased census, in the order the unphased census does the
# same work.
CENSUS_STEPS = (CENSUS_PACKAGING, *CENSUS_PHASES)
# Keep the original five-step CLI and the unphased commands unchanged.
# Only the isolated workflow requests the extra build receipt.
ISOLATED_STEPS = (CENSUS_PACKAGING, "naive-build", "test-build", "test", "list-standalone", "list-workspace")
# What each step's part holds beside `crate` and `phase`: for the packaging
# the crate's unpacked directory in OUT/ws, which the commands build in; for
# a command its exit code and what the row reads of its output.
CENSUS_PART_MEMBERS = {
    CENSUS_PACKAGING: {"package": str},
    "naive-build": {"rc": int},
    "test-build": {"rc": int},
    "test": {"rc": int, "results": list},
    "list-standalone": {"rc": int, "listing": str},
    "list-workspace": {"rc": int, "listing": str},
}


def census_phase(phase: str, crate: str, features: list[str], workspace_features: list[str], root: pathlib.Path,
                 ws: pathlib.Path, logs: pathlib.Path, standalone_env: dict[str, str],
                 workspace_env: dict[str, str], echo: bool = False) -> dict:
    """Run the census command `phase` names for `crate` and return its part:
    the exit code and what the row reads of the output. With `echo` the
    command's output is also printed while it runs (`run`)."""
    feature_args = ["--features", ",".join(features)] if features else []
    if phase == "naive-build":
        rc, _ = run([cargo(), "test", "-p", crate, "--no-run"], ws, standalone_env, logs / f"{crate}.naive.log",
                    echo=echo)
        return {"rc": rc}
    if phase in ("test-build", "test"):
        command = [cargo(), "test", "-p", crate, *feature_args, "--no-fail-fast"]
        if phase == "test-build":
            command.append("--no-run")
        rc, output = run(command, ws, standalone_env, logs / f"{crate}.{phase}.log", echo=echo)
        if phase == "test-build":
            return {"rc": rc}
        results = re.findall(r"test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored", output)
        return {"rc": rc, "results": results}
    if phase == "list-standalone":
        rc, output = run([cargo(), "test", "-p", crate, *feature_args, "--", "--list", "--format", "terse"],
                         ws, standalone_env, logs / f"{crate}.list-standalone.log", echo=echo)
        return {"rc": rc, "listing": output}
    if phase == "list-workspace":
        workspace_feature_args = ["--features", ",".join(workspace_features)] if workspace_features else []
        rc, output = run([cargo(), "test", "-p", crate, *workspace_feature_args, "--", "--list", "--format", "terse"],
                         root, workspace_env, logs / f"{crate}.list-workspace.log", echo=echo)
        return {"rc": rc, "listing": output}
    raise UsageError(f"--phase must be one of {', '.join(ISOLATED_STEPS[1:])}, got {phase!r}")


def census_row(crate: str, features: list[str], stack: str, entry: dict, parts: dict[str, dict],
               standalone_dir: str, workspace_dir: str) -> dict:
    """The crate's row of census.json, from the parts of its four commands."""
    row: dict = {"crate": crate, "features": features, "stack": stack, "problems": []}
    row["naive_build"] = parts["naive-build"]["rc"] == 0
    if not row["naive_build"]:
        row["problems"].append("default-feature `cargo test --no-run` does not build")
    row["tests_pass"] = parts["test"]["rc"] == 0
    row["results"] = parts["test"]["results"]
    if not row["tests_pass"]:
        row["problems"].append("`cargo test` with the declared features fails")
    rc_s, rc_w = parts["list-standalone"]["rc"], parts["list-workspace"]["rc"]
    if rc_s != 0 or rc_w != 0:
        row["problems"].append(f"listing failed (standalone rc {rc_s}, workspace rc {rc_w})")
    else:
        standalone = parse_listing(parts["list-standalone"]["listing"], standalone_dir)
        workspace = parse_listing(parts["list-workspace"]["listing"], workspace_dir)
        row["targets"] = {t: len(n) for t, n in sorted(standalone.items())}
        row["problems"] += parity(entry, workspace, standalone)
    return row


def census_part_path(out: pathlib.Path, crate: str, phase: str) -> pathlib.Path:
    return out / "parts" / f"{crate}.{phase}.json"


def write_census_part(out: pathlib.Path, crate: str, phase: str, part: dict) -> None:
    path = census_part_path(out, crate, phase)
    path.parent.mkdir(exist_ok=True)
    path.write_text(json.dumps({"crate": crate, "phase": phase, **part}, indent=2) + "\n")


def read_census_part(out: pathlib.Path, crate: str, phase: str) -> dict:
    """The part `phase` wrote for `crate`. A part that is missing, unreadable,
    another crate's or phase's, or without a member the row reads is a usage
    error: a census is never assembled around a command that did not run."""
    path = census_part_path(out, crate, phase)
    try:
        part = json.loads(path.read_text())
    except FileNotFoundError:
        raise UsageError(
            f"the census of {crate} in {out} has no part of phase `{phase}` ({path}); "
            f"the phases run in order in one --out directory: {', '.join(CENSUS_STEPS)}"
        ) from None
    except (OSError, ValueError) as err:
        raise UsageError(f"cannot read the census part {path}: {err}") from None
    members = CENSUS_PART_MEMBERS[phase]
    if (not isinstance(part, dict) or part.get("crate") != crate or part.get("phase") != phase
            or any(type(part.get(name)) is not kind for name, kind in members.items())):
        raise UsageError(f"{path} is not the part of phase `{phase}` of the census of {crate}")
    return part


def discard_standalone_debug(out: pathlib.Path) -> None:
    """Free only this job's compiled tests and dependencies, keeping packages and evidence."""
    runner = pathlib.Path(os.environ.get("RUNNER_TEMP", ""))
    if not runner.is_absolute() or out != runner / "standalone-census":
        raise UsageError("standalone cleanup requires the runner's temporary census directory")
    target = out / "target-standalone"
    debug = target / "debug"
    if any(path.is_symlink() for path in (out, target, debug)):
        raise UsageError("refusing a symlink in the standalone build path")
    try:
        before = shutil.disk_usage(out).free
        if debug.exists():
            shutil.rmtree(debug)
        after = shutil.disk_usage(out).free
    except OSError as err:
        raise UsageError(f"could not reclaim the standalone build: {err}") from err
    print(f"  standalone cleanup: disk_free_mib_before={before // 2**20} "
          f"disk_free_mib_after={after // 2**20}", flush=True)


def census(root: pathlib.Path, crates: list[str], out: pathlib.Path, stack: str, allow_dirty: bool,
           phase: str | None = None) -> int:
    manifest = load_manifest(root)
    all_crates = release_crates(root)
    dirs = crate_dirs(root)
    rust_toolchain = toolchain(root)
    if phase is not None and len(crates) != 1:
        raise UsageError(
            f"--phase runs one step of one crate's census and {len(crates)} crates are selected; "
            "name the crate with --crate"
        )
    # The standalone builds run in out/ws: a Cargo configuration above it (the
    # repository's [env], for one) would reach them, and a downloader has none.
    config = cargo_config_above(out.resolve())
    if config is not None:
        raise UsageError(
            f"--out {out} lies under {config.parent.parent}, whose Cargo configuration ({config}) the standalone "
            "builds would read; choose a directory outside the repository"
        )
    logs = out / "logs"
    ws = out / "ws"
    standalone_env = build_env(stack, out / "target-standalone", rust_toolchain)
    workspace_env = build_env(stack, out / "target-workspace", rust_toolchain)
    earlier: dict[str, dict] = {}
    if phase in (None, CENSUS_PACKAGING):
        out.mkdir(parents=True, exist_ok=False)
        logs.mkdir()
        # Every release crate is unpacked: the selected crates' dependencies must
        # resolve to the unpacked siblings, never to an older registry release.
        unpacked = package_and_unpack(root, all_crates, all_crates, dirs, out, allow_dirty, standalone_env)
        packages = {name: path.name for name, path in unpacked.items()}
        if phase is not None:
            # The packaging step of a phased census ends here, where the
            # unphased census goes on to its first command. A failed
            # packaging has raised above, as it does there.
            (crate,) = crates
            write_census_part(out, crate, phase, {"package": packages[crate]})
            print(f"  {crate:<36}{phase}: unpacked as {packages[crate]}", flush=True)
            return 0
    else:
        # A command's phase continues in the directory the packaging made. It
        # reads every earlier part before it runs its command, so a phase out
        # of order stops here and not after the command's build.
        (crate,) = crates
        # The checkpoint needs the same inputs as the test. A missing
        # checkpoint must never prevent the actual test command from running.
        before = "test" if phase == "test-build" else phase
        earlier = {name: read_census_part(out, crate, name) for name in CENSUS_STEPS[: CENSUS_STEPS.index(before)]}
        if phase == "test-build" and census_part_path(out, crate, "test").exists():
            raise UsageError("test-build must precede test")
        if census_part_path(out, crate, phase).exists():
            raise UsageError(
                f"the census of {crate} in {out} already has the part of phase `{phase}`: "
                "a phase runs once, so that the phases together run the census's commands once each"
            )
        packages = {crate: earlier[CENSUS_PACKAGING]["package"]}
    rows: list[dict] = []
    failed = False
    for crate in crates:
        entry = manifest.get(crate) or {}
        packaged = tomllib.loads((ws / packages[crate] / "Cargo.toml").read_text())
        features = standalone_features(packaged)
        # The workspace runs the crate's tests with `workspace-tests` too when
        # it declares that feature: every workspace test build passes it (no
        # dev-dependency does), and the parity takes the tests it gates out
        # again (ci/standalone-workspace-only.toml).
        workspace_features = [*features, *([WORKSPACE_TESTS] if WORKSPACE_TESTS in (packaged.get("features") or {}) else [])]
        shared = (crate, features, workspace_features, root, ws, logs, standalone_env, workspace_env)
        if phase is None:
            parts = {name: census_phase(name, *shared) for name in CENSUS_PHASES}
        else:
            # A phase runs for hours in a step of its own: its command's
            # output goes to the step's log as it arrives, so a step that
            # never ends still shows how far its command came. The command,
            # its log and its part are the ones of a census that prints
            # nothing while it runs.
            # All prior parts and the unpacked manifest are readable. Only
            # the workspace build remains, with its own target directory.
            if phase == "list-workspace" and os.environ.get("STANDALONE_CENSUS_DISCARD_DEBUG") == "1":
                discard_standalone_debug(out)
            part = census_phase(phase, *shared, echo=True)
            write_census_part(out, crate, phase, part)
            print(f"  {crate:<36}{phase}: exit code {part['rc']}", flush=True)
            if phase != CENSUS_PHASES[-1]:
                # A phase fails as its command fails: its part holds the exit
                # code for the row, and the step that ran it is not green.
                # The later phases still run their commands, as the unphased
                # census does after a failed one.
                return 0 if part["rc"] == 0 else 1
            parts = {**earlier, phase: read_census_part(out, crate, phase)}
        row = census_row(crate, features, stack, entry, parts, packages[crate], str(dirs[crate].relative_to(root)))
        failed |= bool(row["problems"])
        rows.append(row)
        print(f"  {crate:<36}{'FAIL' if row['problems'] else 'OK'}", flush=True)
        for problem in row["problems"]:
            print(f"      {problem}", flush=True)
    (out / "census.json").write_text(json.dumps(rows, indent=2) + "\n")
    return 1 if failed else 0


# ---------------------------------------------------------------------------
# Published floor (one product against the registry)
# ---------------------------------------------------------------------------

PRODUCTS = pathlib.Path("ci") / "products.json"


def load_product(root: pathlib.Path, name: str) -> dict:
    try:
        products = json.loads((root / PRODUCTS).read_text())["products"]
    except (OSError, ValueError, KeyError) as err:
        raise UsageError(f"cannot read {PRODUCTS}: {err}") from err
    for product in products:
        if product.get("name") == name:
            if not product.get("root"):
                raise UsageError("Core has no published floor: it is the dependency the floor checks")
            return product
    raise UsageError(f"{PRODUCTS} lists no product {name!r}")


def workspace_members(root: pathlib.Path) -> list[dict]:
    out = subprocess.run(
        [cargo(), "metadata", "--no-deps", "--format-version", "1"],
        cwd=root, check=True, capture_output=True, text=True,
    ).stdout
    meta = json.loads(out)
    members = set(meta["workspace_members"])
    return [pkg for pkg in meta["packages"] if pkg["id"] in members]


def under(path: pathlib.Path, root: pathlib.Path) -> bool:
    try:
        path.relative_to(root)
        return True
    except ValueError:
        return False


def toml_value(value) -> str:
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return str(value)
    if isinstance(value, str):
        return json.dumps(value)
    if isinstance(value, list):
        return "[" + ", ".join(toml_value(item) for item in value) + "]"
    if isinstance(value, dict):
        return "{ " + ", ".join(f"{json.dumps(key)} = {toml_value(item)}" for key, item in value.items()) + " }"
    raise UsageError(f"cannot write {value!r} as TOML")


def toml_document(document: dict) -> str:
    """A manifest as TOML: scalar keys first, then tables, then arrays of
    tables (the subset Cargo manifests use)."""
    lines: list[str] = []

    def table(prefix: str, body: dict) -> None:
        scalars = {k: v for k, v in body.items() if not isinstance(v, dict) and not (isinstance(v, list) and v and all(isinstance(i, dict) for i in v))}
        tables = {k: v for k, v in body.items() if isinstance(v, dict)}
        arrays = {k: v for k, v in body.items() if isinstance(v, list) and v and all(isinstance(i, dict) for i in v)}
        if prefix and (scalars or not tables):
            lines.append(f"[{prefix}]")
        for key, value in scalars.items():
            lines.append(f"{json.dumps(key)} = {toml_value(value)}")
        if prefix and (scalars or not tables):
            lines.append("")
        for key, value in tables.items():
            table(f"{prefix}.{json.dumps(key)}" if prefix else json.dumps(key), value)
        for key, items in arrays.items():
            for item in items:
                lines.append(f"[[{prefix + '.' if prefix else ''}{json.dumps(key)}]]")
                for k, v in item.items():
                    lines.append(f"{json.dumps(k)} = {toml_value(v)}")
                lines.append("")

    table("", document)
    return "\n".join(lines) + "\n"


def normalized_dependency(name: str, spec, workspace_deps: dict, kept_paths: dict[pathlib.Path, str],
                          crate_dir: pathlib.Path, root: pathlib.Path):
    """A dependency as `cargo package` writes it: workspace inheritance
    resolved, and no `path` for a crate outside the product (`kept_paths`
    maps each product crate's directory to its path in the scratch
    workspace)."""
    if isinstance(spec, str):
        return spec
    spec = dict(spec)
    if spec.pop("workspace", False):
        inherited = workspace_deps.get(name)
        if inherited is None:
            raise UsageError(f"{crate_dir.name}: {name} inherits a workspace dependency the root does not declare")
        inherited = {"version": inherited} if isinstance(inherited, str) else dict(inherited)
        member_features = spec.pop("features", [])
        merged = {**inherited, **spec}
        if member_features or inherited.get("features"):
            merged["features"] = sorted(set(inherited.get("features", [])) | set(member_features))
        spec = merged
        base = root
    else:
        base = crate_dir
    if "path" in spec:
        target = (base / spec["path"]).resolve()
        if target in kept_paths:
            spec["path"] = kept_paths[target]
        else:
            spec.pop("path")
            if "version" not in spec:
                raise UsageError(f"{crate_dir.name}: {name} is a path dependency with no version, so no published build can resolve it")
    return spec


def normalized_manifest(crate_dir: pathlib.Path, root: pathlib.Path, kept_paths: dict[pathlib.Path, str]) -> dict:
    root_manifest = tomllib.loads((root / "Cargo.toml").read_text())
    workspace_package = root_manifest["workspace"].get("package", {})
    workspace_deps = root_manifest["workspace"].get("dependencies", {})
    manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text())
    package = manifest["package"]
    for key, value in list(package.items()):
        if isinstance(value, dict) and value.get("workspace") is True:
            package[key] = workspace_package[key]
    package.pop("workspace", None)

    def dependencies(table: dict) -> dict:
        return {name: normalized_dependency(name, spec, workspace_deps, kept_paths, crate_dir, root)
                for name, spec in table.items()}

    for key in ("dependencies", "dev-dependencies", "build-dependencies"):
        if key in manifest:
            manifest[key] = dependencies(manifest[key])
    for target in (manifest.get("target") or {}).values():
        for key in ("dependencies", "dev-dependencies", "build-dependencies"):
            if key in target:
                target[key] = dependencies(target[key])
    if (manifest.get("lints") or {}).get("workspace") is True:
        manifest["lints"] = root_manifest["workspace"].get("lints", {})
    return manifest


def surface_flags(metadata: dict, members) -> list[str]:
    """`--lib` and `--bins` for the floor members' published surface: each
    flag only when some member has such a target (Cargo refuses `--lib`
    when no selected package has a library)."""
    kinds = {kind for pkg in metadata["packages"] if pkg["name"] in members
             for target in pkg["targets"] for kind in target["kind"]}
    flags = []
    if kinds & {"lib", "rlib", "dylib", "proc-macro"}:
        flags.append("--lib")
    if "bin" in kinds:
        flags.append("--bins")
    if not flags:
        raise UsageError("the product's crates have no library or binary target to check")
    return flags


def resolve_problem(stderr: str) -> str:
    """What keeps a product's declared dependencies from resolving against
    crates.io, from `cargo metadata`'s stderr: the requirements no published
    version satisfies and the crates that are not published at all, else
    cargo's first error line."""
    unmet = sorted(set(re.findall(r"failed to select a version for the requirement `([^`]+)`", stderr)))
    unpublished = sorted(set(re.findall(r"no matching package named `([^`]+)` found", stderr)))
    if unmet or unpublished:
        return "; ".join([*unmet, *(f"{name} is not on crates.io" for name in unpublished)])
    errors = [line.strip().removeprefix("error: ") for line in stderr.splitlines() if line.strip().startswith("error: ")]
    if errors:
        return errors[0]
    lines = [line for line in stderr.strip().splitlines() if line.strip()]
    return lines[-1] if lines else "no output"


def repository_env(root: pathlib.Path) -> str:
    """The repository's Cargo [env] table, as a config file for the scratch
    workspace: the floor builds with the build settings CI tested."""
    config = tomllib.loads((root / ".cargo" / "config.toml").read_text())
    env = config.get("env") or {}
    return "[env]\n" + "".join(f"{json.dumps(key)} = {toml_value(value)}\n" for key, value in env.items())


# A package line of `cargo tree --prefix none`: the name, `v` and the version,
# then the source of a path or git package and `(*)` for a repeated subtree.
TREE_PACKAGE = re.compile(r"^([A-Za-z0-9_-]+) v[0-9]")


def floor_needs(root: pathlib.Path, product_name: str) -> list[str]:
    """The in-repo crates outside the product that the product's own crates
    depend on, sorted: what its floor check resolves from crates.io, read
    from the checkout alone, so before any of those crates is published.

    Cargo's dependency tree names them, asked the way a floor check
    resolves: for the crates the scratch workspace holds as members (a
    product's publishing crates, or all of its crates when it publishes
    none), with every feature of those and their development dependencies
    (a lock holds a member's optional and development dependencies), for
    every target (a lock is not cut to one platform), and a dependency's own
    optional dependency only where a feature turns it on. The tree may name
    a crate the resolution does not need (a development dependency declared
    by path alone is not packaged).

    It names every crate the resolution does, with one exception: an
    optional dependency of a dependency that only a weak dependency feature
    (`dep?/feature`) refers to. The lock holds such a crate, so a floor
    check resolves it, while the tree shows only what the features turn on.
    A wait that reads this list does not read that crate. It is a
    dependency of the crate that declares it, so the release publishes it
    in an earlier level, and a level starts only once the levels before it
    are in the index (scripts/release_crate_levels.py): the wait leans on
    that order for it, and a floor check that still finds it missing stops
    at its resolve stage. The verdict of floor_needs_command names such a
    crate once a floor check has resolved it."""
    product = load_product(root, product_name)
    product_root = (root / product["root"]).resolve()
    try:
        members = workspace_members(root)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as err:
        raise UsageError(f"cannot list the workspace members of {root}: {err}") from err
    own = [pkg["name"] for pkg in members if under(pathlib.Path(pkg["manifest_path"]).parent, product_root)]
    if not own:
        raise UsageError(f"no workspace member lies under {product['root']}/")
    order = product.get("publish_order")
    roots = list(order) if isinstance(order, list) and order else own
    unknown = [name for name in roots if name not in own]
    if unknown:
        raise UsageError(f"{PRODUCTS}: {product_name} publishes crates that are not its own: {', '.join(unknown)}")
    command = [cargo(), "tree", "--locked", "--all-features", "--target", "all",
               "--edges", "normal,build,dev", "--prefix", "none"]
    for name in roots:
        command += ["-p", name]
    env = dict(os.environ)
    env["CARGO_TERM_COLOR"] = "never"
    rust_toolchain = toolchain(root)
    if rust_toolchain:
        env["RUSTUP_TOOLCHAIN"] = rust_toolchain
    try:
        proc = subprocess.run(command, cwd=root, env=env, capture_output=True, text=True)
    except OSError as err:
        raise UsageError(f"cannot run {command[0]}: {err}") from err
    if proc.returncode != 0:
        raise UsageError(f"`{' '.join(command[1:])}` fails: {resolve_problem(proc.stderr)}")
    named = {match.group(1) for match in map(TREE_PACKAGE.match, proc.stdout.splitlines()) if match}
    needs = sorted((named & {pkg["name"] for pkg in members}) - set(own))
    if not needs:
        raise UsageError(f"the dependency tree of {', '.join(roots)} names no in-repo crate outside {product['root']}/")
    return needs


def floor_needs_command(root: pathlib.Path, product_name: str, report: pathlib.Path | None) -> int:
    """Print floor_needs' crates, one a line. With `report` (a floor.json)
    print a verdict instead: 0 when the tree names every crate the
    resolution it records lists, 1 when that resolution lists a crate the
    tree does not name, which a wait that reads the tree did not read.

    A crate only the tree names fails nothing and is printed: the record
    is `cargo metadata` of the scratch workspace with its default features,
    which leaves out a product crate's own optional dependency that no
    default feature enables, while the lock holds that crate and the wait
    is right to read it."""
    needs = floor_needs(root, product_name)
    if report is None:
        print("\n".join(needs))
        return 0
    try:
        listed = sorted({item.split(" ")[0] for item in json.loads(report.read_text())["registry_dependencies"]})
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as err:
        raise UsageError(f"cannot read the resolution {report} records: {err}") from err
    unnamed = sorted(set(listed) - set(needs))
    tree_only = sorted(set(needs) - set(listed))
    if unnamed:
        print(f"{product_name}: the floor resolution lists crates the dependency tree does not name")
        print(f"  only the floor resolution lists: {' '.join(unnamed)}")
    elif tree_only:
        print(f"{product_name}: the dependency tree names the {len(listed)} crates the floor resolution lists, "
              f"and {len(tree_only)} it does not list")
    else:
        print(f"{product_name}: the dependency tree names the {len(needs)} crates the floor resolution lists")
    if tree_only:
        print(f"  only the dependency tree names: {' '.join(tree_only)}")
    return 1 if unnamed else 0


def floor_cpu_usage(html: str) -> list:
    """Cargo's host-wide samples, independent of the unit data and optional."""
    marker = re.search(r"\bconst\s+CPU_USAGE\s*=\s*", html)
    if marker:
        try:
            samples, _ = json.JSONDecoder().raw_decode(html, marker.end())
            if isinstance(samples, list) and all(
                isinstance(pair, list) and len(pair) == 2
                and type(pair[0]) in (int, float) and pair[0] >= 0
                and type(pair[1]) in (int, float) and 0 <= pair[1] <= 100
                for pair in samples
            ):
                return samples
        except (ValueError, RecursionError):
            pass
    return []


def floor_unit_selection(units: list) -> str | None:
    """Compare Cargo's reported units across builds, independent of scheduling.

    Keep duplicates. These rows describe targets and their enabled features,
    not dependency edges, compiler flags or a key for reusing build results.
    """
    selected = []
    for unit in units:
        if not isinstance(unit, dict):
            return None
        identity = [unit.get(key) for key in ("name", "version", "target")]
        features = unit.get("features")
        if not all(isinstance(part, str) for part in identity):
            return None
        if not isinstance(features, list) or not all(isinstance(f, str) for f in features):
            return None
        selected.append([*identity, sorted(features)])
    if not selected:
        return None
    encoded = json.dumps(sorted(selected), separators=(",", ":")).encode()
    return hashlib.sha256(encoded).hexdigest()


def report_floor_timings(
    target: pathlib.Path, in_repo: set[str], *, resolved_lock_sha256: str | None = None
) -> None:
    """Log each in-repo unit and slow dependency separately, even for repeated crates.

    Cargo's HTML is diagnostic only. A change to its format must not change
    the build verdict or the floor record used for candidate reuse.
    """
    try:
        html = (target / "cargo-timings" / "cargo-timing.html").read_text(encoding="utf-8")
        marker = re.search(r"\bconst\s+UNIT_DATA\s*=\s*", html)
        if not marker:
            raise ValueError("missing Cargo unit data")
        units, _ = json.JSONDecoder().raw_decode(html, marker.end())
        if not isinstance(units, list):
            raise ValueError("unexpected Cargo unit data")
        if resolved_lock_sha256 is not None:
            print("floor cargo inputs " + json.dumps({
                "resolved_lock_sha256": resolved_lock_sha256,
                "unit_count": len(units),
                "unit_selection_sha256": floor_unit_selection(units),
            }))
        fields = ("name", "version", "target", "start", "duration", "sections")
        cpu = floor_cpu_usage(html)
        limits = re.search(r"\(jobs=([0-9]{1,6}) ncpu=([0-9]{1,6})\)", html)
        for unit in units:
            if not isinstance(unit, dict):
                continue
            if unit["name"] in in_repo or unit["duration"] >= 30:
                row = {key: unit.get(key) for key in fields}
                if limits:
                    row.update(jobs=int(limits[1]), ncpu=int(limits[2]))
                # Concurrent units share these observations. Never sum them
                # or interpret the host's CPU load as this rustc's usage.
                start, duration = row["start"], row["duration"]
                if cpu and type(start) in (float, int) and type(duration) in (float, int) and duration >= 30:
                    end = start + duration
                    values = [pct for t, pct in cpu if start <= t < end]
                    if values:
                        row["host_cpu"] = {"samples": len(values), "mean_pct": round(sum(values) / len(values), 2)}
                print("floor cargo unit (seconds) " + json.dumps(row))
    except (OSError, ValueError, KeyError, TypeError, RecursionError, OverflowError):
        print("floor cargo timings unavailable")


def floor_build_clock() -> tuple[float, float, float] | None:
    """Linux elapsed time and cumulative CPU used by children this process waited for."""
    if sys.platform != "linux":
        return None
    try:
        times = os.times()
    except (OSError, OverflowError):
        return None
    return times.elapsed, times.children_user, times.children_system


def report_floor_build_clock(before: tuple[float, float, float] | None) -> None:
    # The standalone driver waits for one Cargo command in this interval.
    # Its child CPU includes concurrent compilers. It cannot identify a
    # particular rustc phase or account for work in a separate cache server.
    after = floor_build_clock()
    if before is None or after is None:
        return
    elapsed, user, system = (end - start for start, end in zip(before, after))
    if elapsed > 0 and user >= 0 and system >= 0:
        print("floor cargo process (seconds) " + json.dumps({
            "elapsed": round(elapsed, 3), "children_user": round(user, 3), "children_system": round(system, 3),
        }))


def floor(root: pathlib.Path, product_name: str, out: pathlib.Path, mode: str, allow_dirty: bool,
          resolve_only: bool = False) -> int:
    product = load_product(root, product_name)
    product_root = (root / product["root"]).resolve()
    members = workspace_members(root)
    product_crates = [pkg for pkg in members if under(pathlib.Path(pkg["manifest_path"]).parent, product_root)]
    if not product_crates:
        raise UsageError(f"no workspace member lies under {product['root']}/")
    in_repo = {pkg["name"]: pkg for pkg in members}
    if out.exists():
        raise UsageError(f"--out {out} exists; the floor check writes a fresh directory")
    out.mkdir(parents=True)
    logs = out / "logs"
    logs.mkdir()
    env = build_env("mirror", out / "target", toolchain(root))
    report: dict = {"product": product_name, "mode": mode, "crates": [pkg["name"] for pkg in product_crates],
                    "stage": None, "problems": []}

    def finish(stage: str, problems: list[str]) -> int:
        report["stage"] = stage
        report["problems"] = problems
        (out / "floor.json").write_text(json.dumps(report, indent=2) + "\n")
        if problems:
            verdict = f"not releasable ({stage})"
        elif stage == "resolve":
            verdict = "resolves against published dependencies (resolution only, nothing built)"
        else:
            verdict = "releasable against published dependencies"
        print(f"{product_name}: {verdict}")
        for problem in problems:
            print(f"  {problem}")
        return 1 if problems else 0

    publish_order = product.get("publish_order")
    ws = out / "ws"
    if isinstance(publish_order, list) and publish_order:
        # Package the publishing crates as crates.io receives them. Packaging
        # resolves their dependencies, so every in-repo crate is patched to
        # its path for that step only.
        unknown = [name for name in publish_order if name not in in_repo]
        if unknown:
            raise UsageError(f"{PRODUCTS}: {product_name} publishes unknown crates {', '.join(unknown)}")
        dirs = {name: pathlib.Path(pkg["manifest_path"]).parent for name, pkg in in_repo.items()}
        patched = [name for name, pkg in in_repo.items() if pkg.get("publish") is None or pkg.get("publish")]
        try:
            unpacked = package_and_unpack(root, publish_order, sorted(set(patched) | set(publish_order)), dirs, out, allow_dirty, env)
        except OversizedPackage as err:
            # A crate file the registry would refuse: nothing to resolve or
            # build, whatever its dependencies.
            return finish("package", err.problems)
        report["package_bytes"] = {
            name: archive.stat().st_size
            for name, archive in packaged_archives(pathlib.Path(env["CARGO_TARGET_DIR"]) / "package", publish_order).items()
        }
        floor_members = {name: path for name, path in unpacked.items()}
    else:
        # An unpublished product: its manifests normalized as cargo package
        # would write them; the product's own crates keep their paths.
        ws.mkdir()
        floor_members = {}
        crate_dirs_by_name = {pkg["name"]: pathlib.Path(pkg["manifest_path"]).parent.resolve() for pkg in product_crates}
        kept = {directory: f"../{name}" for name, directory in crate_dirs_by_name.items()}
        for name, crate_dir in crate_dirs_by_name.items():
            target = ws / name
            shutil.copytree(crate_dir, target, ignore=shutil.ignore_patterns("target", "BUILD.bazel"))
            (target / "Cargo.toml").write_text(toml_document(normalized_manifest(crate_dir, root, kept)))
            floor_members[name] = target
        member_list = "".join(f'    "{path.name}",\n' for path in floor_members.values())
        (ws / "Cargo.toml").write_text(f'[workspace]\nresolver = "2"\nmembers = [\n{member_list}]\n')
        shutil.copyfile(root / "Cargo.lock", ws / "Cargo.lock")
    (ws / ".cargo").mkdir(exist_ok=True)
    (ws / ".cargo" / "config.toml").write_text(repository_env(root))

    # Resolve: every other in-repo crate from crates.io at the declared
    # version, never a path or git source.
    proc = subprocess.run([cargo(), "metadata", "--format-version", "1"], cwd=ws, env=env, capture_output=True, text=True)
    (logs / "resolve.log").write_text(f"$ cargo metadata\n# cwd {ws}\n{proc.stderr}\n# rc {proc.returncode}\n")
    if proc.returncode != 0:
        return finish("resolve", [f"declared dependency versions do not resolve from crates.io: {resolve_problem(proc.stderr)}"])
    resolved = json.loads(proc.stdout)
    problems = []
    for pkg in resolved["packages"]:
        if pkg["name"] in floor_members:
            continue
        if pkg["name"] in in_repo:
            source = pkg.get("source") or "path"
            if not source.startswith("registry+"):
                problems.append(f"{pkg['name']} {pkg['version']} comes from {source}, not crates.io")
    if problems:
        return finish("resolve", problems)
    report["registry_dependencies"] = sorted(
        f"{pkg['name']} {pkg['version']}" for pkg in resolved["packages"] if pkg["name"] in in_repo and pkg["name"] not in floor_members
    )
    # The resolution the build uses (and a later resolution compares with):
    # cargo metadata rewrote the seeded lock of the scratch workspace.
    lock = ws / "Cargo.lock"
    if not lock.is_file():
        return finish("resolve", ["the scratch workspace has no Cargo.lock after resolution"])
    report["lock_sha256"] = hashlib.sha256(lock.read_bytes()).hexdigest()
    if resolve_only:
        return finish("resolve", [])

    command = [cargo(), "check" if mode == "pr" else "build", "--workspace", *surface_flags(resolved, floor_members)]
    timed = product_name == "meta" and mode == "release"
    if timed:
        command.append("--timings")
    before = floor_build_clock() if timed else None
    rc, output = run(command, ws, env, logs / "build.log")
    if timed:
        if rc == 0:
            report_floor_build_clock(before)
        # A failed build can leave only a prefix of the unit selection.
        report_floor_timings(
            out / "target", set(in_repo), resolved_lock_sha256=report["lock_sha256"] if rc == 0 else None
        )
    if rc != 0:
        errors = [line for line in output.splitlines() if line.startswith("error")][:10]
        return finish("build", [f"`{' '.join(command[1:])}` against the published dependencies fails", *errors])
    return finish("build", [])


# ---------------------------------------------------------------------------


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    census_parser = sub.add_parser("census")
    census_parser.add_argument("--out", required=True, type=pathlib.Path)
    census_parser.add_argument("--crate", action="append", default=[])
    census_parser.add_argument("--stack", choices=("mirror", "default"), default="mirror")
    census_parser.add_argument("--allow-dirty", action="store_true")
    census_parser.add_argument("--shard", default="1/1", help="K/N: test every Nth crate starting at the Kth")
    census_parser.add_argument("--phase", choices=ISOLATED_STEPS,
                               help="run this one step of the one selected crate's census")
    guard_parser = sub.add_parser("guard")
    guard_parser.add_argument("--crate", action="append", default=[])
    floor_parser = sub.add_parser("floor")
    floor_parser.add_argument("--product", required=True)
    floor_parser.add_argument("--out", required=True, type=pathlib.Path)
    floor_parser.add_argument("--mode", choices=("pr", "release"), default="pr")
    floor_parser.add_argument("--allow-dirty", action="store_true")
    floor_parser.add_argument("--no-build", action="store_true",
                              help="stop after resolution: package, unpack and resolve, build nothing")
    needs_parser = sub.add_parser("floor-needs")
    needs_parser.add_argument("--product", required=True)
    needs_parser.add_argument("--root", type=pathlib.Path, default=ROOT,
                              help="the checkout whose dependency tree is read (default: this script's)")
    needs_parser.add_argument("--covers-report", type=pathlib.Path,
                              help="a floor.json: print a verdict, exit 1 when its resolution lists a crate "
                                   "the tree does not name")
    size_parser = sub.add_parser("package-size")
    size_parser.add_argument("--product", required=True)
    size_parser.add_argument("--package-dir", required=True, type=pathlib.Path,
                             help="the directory the crate files were packaged into (<target>/package)")
    args = parser.parse_args(argv)
    try:
        if args.command == "floor":
            return floor(ROOT, args.product, args.out, args.mode, args.allow_dirty, resolve_only=args.no_build)
        if args.command == "floor-needs":
            return floor_needs_command(args.root.resolve(), args.product, args.covers_report)
        if args.command == "package-size":
            return package_size(ROOT, args.product, args.package_dir)
        crates = release_crates(ROOT)
        if args.crate:
            unknown = sorted(set(args.crate) - set(crates))
            if unknown:
                raise UsageError(f"not release crates: {', '.join(unknown)}")
            crates = [name for name in crates if name in set(args.crate)]
        if args.command == "guard":
            return guard(ROOT, crates)
        match = re.fullmatch(r"([1-9][0-9]*)/([1-9][0-9]*)", args.shard)
        if not match or int(match.group(1)) > int(match.group(2)):
            raise UsageError(f"--shard must be K/N with 1 <= K <= N, got {args.shard}")
        k, n = int(match.group(1)), int(match.group(2))
        crates = crates[k - 1 :: n]
        return census(ROOT, crates, args.out, args.stack, args.allow_dirty, args.phase)
    except OversizedPackage as err:
        print_size_problems(err.problems)
        return 1
    except UsageError as err:
        print(f"published_crates_standalone: {err}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
