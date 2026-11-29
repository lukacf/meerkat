#!/usr/bin/env python3
"""Verify MODULE.bazel.lock still matches the workspace files it recorded.

The crate_universe module extension records every workspace manifest and
Cargo.lock as an extension input, each with its sha256. Change Cargo.lock and
skip the module-lock refresh, and Bazel refuses with "MODULE.bazel.lock is no
longer up-to-date" - which is how a one-line lock heal took out all four
BuildBuddy release-binary lanes after tests and CI were already green.

`bb mod deps --lockfile_mode=error` is the authority, but it needs the pinned
CLI and network. This check needs neither: the recorded hashes are in the lock
file, so staleness of the workspace-file inputs is decidable offline, which is
what makes it runnable on every push and in the release preflight.

It also reads MODULE.bazel: every crate repository declared there
(`crate.from_cargo`, `crate.from_specs`) must name a Cargo lockfile, and the
module lock must record that file. A repository without one resolves its
transitive crates from the registry as it stands on every evaluation of the
extension, so any module lock refresh would carry unrelated crate upgrades;
that is how the Bazel-only `meerkat_live_crates` set drifted before it got
tools/bazel/meerkat_live_crates.Cargo.lock.

What it reads of MODULE.bazel, and what it refuses because it cannot read it.
A call is read only in the form this repository writes: `crate.from_cargo(` or
`crate.from_specs(` at the start of a line, one attribute per line, closed by
`)` at the start of a line; a commented-out attribute is not an attribute.
Any other spelling (a call on one line, a call through another name bound to
the extension, an indented call) is refused, two ways: every `from_cargo(` /
`from_specs(` outside comment lines must be a call that was read, and every
crate repository the module lock records (its `_generate_repo` entries) must
be one that was read. Known limit: the check reads text, not Starlark. A
multi-line string can make a line look like the attribute within a call, or
like a comment line (a line of the string that begins with `#` is skipped, and
a call on it is not counted), and a call with no `from_cargo(` /
`from_specs(` token at all (through `getattr`, say) is caught only by the
module lock's record, so only once the module lock was refreshed with it.
Each of these takes intent.

It does not see how a recorded file was changed, only that the module lock
records the file's current digest.

Usage: check_bazel_module_lock_inputs.py REPO_ROOT [MODULE_LOCK_PATH [MODULE_BAZEL_PATH]]
"""

from __future__ import annotations

import hashlib
import json
import pathlib
import re
import sys

try:
    import tomllib
except ModuleNotFoundError:  # pragma: no cover - exercised only on Python < 3.11
    import tomli as tomllib

MAIN_REPO_FILE_PREFIX = "FILE:@@//"
CRATE_HUB_RULE_SUFFIX = "//crate_universe:extensions.bzl%_generate_repo"

CRATE_REPOSITORY_CALL = re.compile(
    r"^crate\.(from_cargo|from_specs)\(\n(.*?)^\)", re.MULTILINE | re.DOTALL
)
CRATE_REPOSITORY_TOKEN = re.compile(r"\bfrom_(?:cargo|specs)\s*\(")
COMMENT_LINE = re.compile(r"^\s*#")
NAME_ATTRIBUTE = re.compile(r'^\s*name = "([^"]+)",', re.MULTILINE)
CARGO_LOCKFILE_ATTRIBUTE = re.compile(r'^\s*cargo_lockfile = "([^"]*)",', re.MULTILINE)
MAIN_REPO_LABEL = re.compile(r"^//([^:@]*):([^:@]+)$")


def crate_repository_lockfiles(module_text: str) -> tuple[dict[str, str], list[str], set[str]]:
    """Read MODULE.bazel's crate repositories.

    Returns (repository name -> repo-relative Cargo lockfile path, errors,
    the names of every repository whose call was read).
    """

    lockfiles: dict[str, str] = {}
    errors: list[str] = []
    names_read: set[str] = set()
    calls_read = 0
    for match in CRATE_REPOSITORY_CALL.finditer(module_text):
        calls_read += 1
        tag, body = match.group(1), match.group(2)
        name_match = NAME_ATTRIBUTE.search(body)
        # rules_rust names an unnamed repository `crates`.
        name = name_match.group(1) if name_match else "crates"
        names_read.add(name)
        lock_match = CARGO_LOCKFILE_ATTRIBUTE.search(body)
        if lock_match is None:
            errors.append(
                f"MODULE.bazel: crate repository `{name}` (crate.{tag}) names no cargo_lockfile; "
                "every evaluation would resolve its crates from the registry as it stands"
            )
            continue
        label = MAIN_REPO_LABEL.match(lock_match.group(1))
        if label is None:
            errors.append(
                f"MODULE.bazel: crate repository `{name}` cargo_lockfile "
                f"{lock_match.group(1)!r} is not a //package:file label of this repository"
            )
            continue
        package, file_name = label.group(1), label.group(2)
        lockfiles[name] = f"{package}/{file_name}" if package else file_name
    tokens = sum(
        len(CRATE_REPOSITORY_TOKEN.findall(line))
        for line in module_text.splitlines()
        if not COMMENT_LINE.match(line)
    )
    if tokens > calls_read:
        errors.append(
            f"MODULE.bazel: {tokens} crate repository call(s) (`from_cargo(` / `from_specs(` "
            f"outside comment lines), of which this check can read {calls_read}; a call it cannot "
            "read may leave a repository without a Cargo lockfile. Write each as "
            "`crate.from_cargo(` or `crate.from_specs(` at the start of a line, one attribute "
            "per line, closed by `)` at the start of a line"
        )
    if not calls_read and not errors:
        errors.append(
            "MODULE.bazel: declares no crate repository (crate.from_cargo / crate.from_specs); "
            "this check can no longer see an unlocked one"
        )
    return lockfiles, errors, names_read


def recorded_crate_repositories(lock: dict) -> set[str]:
    """Names of the crate repositories the module lock records (their hub repositories)."""

    names: set[str] = set()
    for extension in lock.get("moduleExtensions", {}).values():
        for scope in extension.values():
            if not isinstance(scope, dict):
                continue
            specs = scope.get("generatedRepoSpecs")
            if not isinstance(specs, dict):
                continue
            for repo, spec in specs.items():
                if isinstance(spec, dict) and str(spec.get("repoRuleId", "")).endswith(
                    CRATE_HUB_RULE_SUFFIX
                ):
                    names.add(repo)
    return names


def recorded_main_repo_files(lock: dict) -> dict[str, str]:
    """Map repo-relative path -> recorded sha256 for main-repo file inputs."""

    recorded: dict[str, str] = {}
    for extension in lock.get("moduleExtensions", {}).values():
        for scope in extension.values():
            if not isinstance(scope, dict):
                continue
            inputs = scope.get("recordedInputs") or []
            entries = inputs.values() if isinstance(inputs, dict) else inputs
            for entry in entries:
                if not isinstance(entry, str) or not entry.startswith(MAIN_REPO_FILE_PREFIX):
                    continue
                body = entry[len(MAIN_REPO_FILE_PREFIX) :]
                path, _, digest = body.partition(" ")
                recorded[path] = digest
    return recorded


def workspace_input_files(root: pathlib.Path) -> list[str]:
    """Workspace files crate_universe must have recorded: root manifest, lock, members."""

    workspace = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]
    required = ["Cargo.toml", "Cargo.lock"]
    for member in workspace.get("members", []):
        if "*" in member:
            for path in sorted(root.glob(member)):
                if (path / "Cargo.toml").exists():
                    required.append(f"{path.relative_to(root).as_posix()}/Cargo.toml")
        else:
            required.append(f"{member}/Cargo.toml")
    return required


def main() -> int:
    if len(sys.argv) not in (2, 3, 4):
        print(
            "Usage: check_bazel_module_lock_inputs.py REPO_ROOT "
            "[MODULE_LOCK_PATH [MODULE_BAZEL_PATH]]",
            file=sys.stderr,
        )
        return 2

    root = pathlib.Path(sys.argv[1])
    lock_path = pathlib.Path(sys.argv[2]) if len(sys.argv) >= 3 else root / "MODULE.bazel.lock"
    module_path = pathlib.Path(sys.argv[3]) if len(sys.argv) == 4 else root / "MODULE.bazel"

    try:
        lock = json.loads(lock_path.read_text())
    except FileNotFoundError:
        print(f"{lock_path}: module lockfile is missing", file=sys.stderr)
        return 1
    except json.JSONDecodeError as error:
        print(f"{lock_path}: module lockfile is not valid JSON: {error}", file=sys.stderr)
        return 1

    try:
        module_text = module_path.read_text()
    except FileNotFoundError:
        print(f"{module_path}: module file is missing", file=sys.stderr)
        return 1
    crate_lockfiles, unlocked, names_read = crate_repository_lockfiles(module_text)
    recorded_hubs = recorded_crate_repositories(lock)
    for name in sorted(recorded_hubs - names_read):
        unlocked.append(
            f"{lock_path.name} records crate repository `{name}`, which this check did not read "
            "in MODULE.bazel: a call it cannot read, or a module lock that is out of date"
        )

    recorded = recorded_main_repo_files(lock)
    if not recorded:
        print(f"{lock_path}: records no main-repo file inputs", file=sys.stderr)
        print(
            "  crate_universe records every workspace manifest; an empty set means "
            "this check can no longer see staleness.",
            file=sys.stderr,
        )
        return 1

    stale: list[str] = []
    for relative_path, digest in sorted(recorded.items()):
        candidate = root / relative_path
        try:
            actual = hashlib.sha256(candidate.read_bytes()).hexdigest()
        except FileNotFoundError:
            stale.append(f"{relative_path}: recorded as an extension input but no longer exists")
            continue
        if actual != digest:
            stale.append(f"{relative_path}: recorded {digest[:12]}, on disk {actual[:12]}")

    missing = [path for path in workspace_input_files(root) if path not in recorded]
    unrecorded_locks = [
        f"{path}: Cargo lockfile of crate repository `{name}` is not recorded as an extension input"
        for name, path in sorted(crate_lockfiles.items())
        if path not in recorded and path not in missing
    ]
    unrecorded_locks += [
        f"crate repository `{name}` is declared in MODULE.bazel, but the module lock records no such repository"
        for name in sorted(names_read - recorded_hubs)
    ]

    if unlocked:
        print(
            f"{module_path}: a crate repository has no Cargo lockfile, or its call cannot be read:",
            file=sys.stderr,
        )
        for error in unlocked:
            print(f"  - {error}", file=sys.stderr)
        print("", file=sys.stderr)
        print("Give each one (cargo_lockfile = \"//package:file\"), as meerkat_live_crates has in", file=sys.stderr)
        print("tools/bazel/meerkat_live_crates.Cargo.lock, then: make buildbuddy-lock-update", file=sys.stderr)

    if stale or missing or unrecorded_locks:
        print(f"{lock_path} is out of date:", file=sys.stderr)
        for error in stale:
            print(f"  - {error}", file=sys.stderr)
        for path in missing:
            print(f"  - {path}: workspace file is not recorded as an extension input", file=sys.stderr)
        for error in unrecorded_locks:
            print(f"  - {error}", file=sys.stderr)
        print("", file=sys.stderr)
        print("Refresh with: make buildbuddy-lock-update", file=sys.stderr)
        print("Then stage MODULE.bazel.lock (and tools/bazel/meerkat_live_crates.Cargo.lock when", file=sys.stderr)
        print("the refresh changed it). Bazel refuses stale module locks in", file=sys.stderr)
        print("error mode, which is every BuildBuddy release-binary lane.", file=sys.stderr)

    if unlocked or stale or missing or unrecorded_locks:
        return 1

    print(f"{lock_path}: {len(recorded)} recorded workspace inputs match on-disk content")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
