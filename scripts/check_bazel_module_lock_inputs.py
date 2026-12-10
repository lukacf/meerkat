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

It also holds the generated rows to the Cargo lockfiles. The recorded digests
say which files an evaluation read; they do not say that the generated rows
beside them belong to those files, and Bazel does not ask. Beside the
generated rows Bazel records, for the extension, its inputs (the workspace
files this check reads, and entries for the environment and for repository
mappings, which it does not read), a digest of the extension's own code and
a digest of its use in MODULE.bazel. While none of these
differs, `bb mod deps --lockfile_mode=error` accepts the module lock as it
stands and `make buildbuddy-lock-update` changes nothing in it, whatever its
generated rows name. A module lock changed as text, by
hand or by a merge of two versions of it, can be in that state. So every
crate repository the module lock generates
(`<repository>__<crate>-<version>`) must be a package of that repository's
Cargo lockfile, with the lockfile's checksum where both state one. The check
runs in one direction only: the module lock generates no repository for some
of the packages Cargo.lock holds, so a lockfile row without a repository is
not an error. And it compares name, version and checksum, not the generated
build files: two module locks that differ only there are not told apart here.

No row passes because this check did not look at it. In a scope of the crate
extension every generated repository has to be a crate repository (a hub) or
a row under one of that scope's hubs; a row under none is refused. Each scope
is read on its own, and each record of a file is held to the file, so a
second scope or a second record cannot stand in for the first. A JSON key
written twice in one object is refused (a reader would keep one of the two
and never see the other), and so is valid JSON of another shape than a module
lock, with a message that names the place. The shape is checked only as far
as this check reads: the levels down to each generated repository and its
rule in every extension (that is how a crate repository is found), a row's
attributes and checksum only in a scope that holds crate repositories.

Every file is read as UTF-8, whatever the locale.

Usage: check_bazel_module_lock_inputs.py REPO_ROOT [MODULE_LOCK_PATH [MODULE_BAZEL_PATH]]

Exit status. Each has one meaning; a caller that only wants to know whether
the module lock is accepted treats every nonzero status as a refusal.
  0  Accepted. Prints "<module lock>: N recorded workspace inputs match
     on-disk content; M generated crate repositories are rows of their
     Cargo lockfiles".
  2  Usage.
  4  Out of date: the module lock was judged not to record the workspace as
     it is, whatever else is refused with it. Either an input it records
     differs from its file, or names a file that does not exist; or it does
     not record something it has to: the root Cargo.toml or Cargo.lock, a
     member's manifest, the Cargo lockfile of a crate repository, a crate
     repository that MODULE.bazel declares. Prints "<module lock> is out of
     date:", each finding, and the refresh command, which is the advice for
     those findings. Rows the Cargo lockfiles do not account for are listed
     after them, in one or two lists, and a last line for each list says
     what the refresh does for its rows. List A: rows in a `general` scope
     one of whose own recorded inputs does not match the tree; the refresh
     evaluates the extension of such a scope, and an evaluation writes its
     rows anew. List B: every other row; there it was not judged, because
     no input that the rows' own scope records was found to differ (an
     input that only another extension or another scope records says
     nothing of this one), or because the scope is not `general` (one
     platform's) and which scopes a refresh evaluates is not known here.
  3  Foreign rows only: the module lock records the workspace as it is,
     everything could be read, and generated rows are not accounted for by
     the Cargo lockfiles: a row that is no package of its repository's
     lockfile, a row whose checksum is not the lockfile's, a row under no
     crate repository of its scope. Prints "<module lock> generates rows
     that the Cargo lockfiles do not account for:", each row, and how to put
     back a module lock that an evaluation wrote.
  1  Any other refusal, with nothing judged out of date. Something could not
     be read, so a part of the check was not made: the module lock is
     missing, is not UTF-8 text, is not JSON, writes a key twice, has another
     shape, is nested deeper than the parser reads, holds a value the parser
     does not convert, or records a path that cannot be one; MODULE.bazel,
     the root
     Cargo.toml, a recorded input or a Cargo lockfile cannot be read, the
     members of the workspace cannot be found (a directory that may not be
     listed or searched, a member pattern this check does not read), or a
     lockfile's `package` is no array of tables. Or a crate repository in
     MODULE.bazel names no lockfile, or its call cannot be read. Or the
     module lock records a crate repository that this check did not read in
     MODULE.bazel (a call in another form, or no declaration; which of the
     two is not judged). Or the
     module lock records no workspace file. Each prints its own line and
     what it needs. Rows the Cargo lockfiles do not account for are listed
     here too, under the heading of status 3, but without its advice: that
     every workspace file the lock records matches, and what would put the
     rows right, is said only where every part of the check was made.
An uncaught error of this script would also end in 1, with a traceback. Every
file and directory it reads is read under a handler, so one that is missing,
is a directory where a file is read, may not be read or searched, is not
UTF-8 text or is not of its format is a refusal with its line; so is a file
nested deeper than its parser reads, or holding a value its parser does not
convert. Both output streams write a character
their encoding does not have as an escape. Two errors are known to be left:
running out of memory on a very large file, and an output stream that is
closed while this check writes to it. And an error in the logic below would
still end that way.

Which `workspace.members` patterns it reads. An entry with a wildcard (`*`,
`?`, `[`) is a pattern. The members a pattern matches are found by pathlib's
glob, which passes over a directory it may not list. So a pattern is read
only with one wildcard part, its last (`crates/*`, the form this repository
writes): the directory before it is listed under a handler, and so is each
member directory found. A pattern with a wildcard in an earlier part, or
with `**`, would be matched through directories that no handler reads; it is
refused (status 1), not matched in part.

Four callers run this script: `make verify-bazel-module-lock-inputs`,
scripts/pre-push-bazel-locks.sh, scripts/buildbuddy-module-lock-update and
.github/workflows/renovate-bazel-lock.yml (which runs the base commit's copy).
Each treats every nonzero status as a refusal. Only the refresh command tells
them apart, to end with a sentence that is true of the outcome it follows.
"""

from __future__ import annotations

import hashlib
import json
import os
import pathlib
import re
import sys

try:
    import tomllib
except ModuleNotFoundError:  # pragma: no cover - exercised only on Python < 3.11
    import tomli as tomllib

MAIN_REPO_FILE_PREFIX = "FILE:@@//"
CRATE_HUB_RULE_SUFFIX = "//crate_universe:extensions.bzl%_generate_repo"
CRATE_EXTENSION_SUFFIX = "//crate_universe:extensions.bzl%crate"
ENCODING = "utf-8"
# The JSON and TOML parsers stop at a depth of nesting (RecursionError).
NESTED_TOO_DEEP = "it is nested deeper than this check's parser reads"

ACCEPTED = 0
REFUSED = 1
USAGE = 2
FOREIGN_ROWS_ONLY = 3
OUT_OF_DATE = 4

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


def recorded_crate_repositories(scopes: list[tuple[str, str, dict]]) -> set[str]:
    """Names of the crate repositories the module lock records (their hub repositories)."""

    names: set[str] = set()
    for _extension_id, _scope_id, scope in scopes:
        for repo, spec in scope.get("generatedRepoSpecs", {}).items():
            if spec.get("repoRuleId", "").endswith(CRATE_HUB_RULE_SUFFIX):
                names.add(repo)
    return names


class LockRefused(Exception):
    """The file cannot be read as a module lock; the message says why."""


def reject_duplicate_keys(pairs: list[tuple[str, object]]) -> dict:
    """json's object hook: a key written twice in one object is refused, not resolved.

    Python keeps the later value, so a row written twice would be judged by
    its second form alone and its first never seen.
    """

    seen: dict = {}
    for key, value in pairs:
        if key in seen:
            raise LockRefused(f"JSON key {key!r} is written twice in one object")
        seen[key] = value
    return seen


def crate_hubs(specs: dict) -> list[str]:
    """The crate repositories (hubs) one scope records, longest name first."""

    return sorted(
        (
            repo
            for repo, spec in specs.items()
            if spec.get("repoRuleId", "").endswith(CRATE_HUB_RULE_SUFFIX)
        ),
        key=len,
        reverse=True,
    )


def is_crate_scope(extension_id: str, specs: dict) -> bool:
    """A scope whose rows this check reads: the crate extension's, or one that records a hub."""

    return extension_id.endswith(CRATE_EXTENSION_SUFFIX) or bool(crate_hubs(specs))


def extension_scopes(lock: object) -> list[tuple[str, str, dict]]:
    """Every (extension, scope, content) of the module lock, with the shape this check reads.

    Valid JSON of another shape is refused here with a message, so that no
    reader below meets a value it would skip or fail on.
    """

    if not isinstance(lock, dict):
        raise LockRefused("the top level is not a JSON object")
    extensions = lock.get("moduleExtensions", {})
    if not isinstance(extensions, dict):
        raise LockRefused("`moduleExtensions` is not a JSON object")
    scopes: list[tuple[str, str, dict]] = []
    for extension_id, extension in extensions.items():
        if not isinstance(extension, dict):
            raise LockRefused(f"module extension {extension_id!r} is not a JSON object")
        for scope_id, scope in extension.items():
            where = f"module extension {extension_id!r}, scope {scope_id!r}"
            if not isinstance(scope, dict):
                raise LockRefused(f"{where} is not a JSON object")
            specs = scope.get("generatedRepoSpecs", {})
            if not isinstance(specs, dict):
                raise LockRefused(f"{where}: `generatedRepoSpecs` is not a JSON object")
            for repo, spec in specs.items():
                row = f"{where}: generated repository {repo!r}"
                if not isinstance(spec, dict):
                    raise LockRefused(f"{row} is not a JSON object")
                if not isinstance(spec.get("repoRuleId", ""), str):
                    raise LockRefused(f"{row}: `repoRuleId` is not a string")
            # Attributes are read only of rows under a crate repository. In
            # any other extension their form is that extension's business: a
            # rule there may take a `sha256` that is no string.
            if is_crate_scope(extension_id, specs):
                for repo, spec in specs.items():
                    row = f"{where}: generated repository {repo!r}"
                    attributes = spec.get("attributes", {})
                    if not isinstance(attributes, dict):
                        raise LockRefused(f"{row}: `attributes` is not a JSON object")
                    if "sha256" in attributes and not isinstance(attributes["sha256"], str):
                        raise LockRefused(f"{row}: `sha256` is not a string")
            if not isinstance(scope.get("recordedInputs", []), (list, dict)):
                raise LockRefused(f"{where}: `recordedInputs` is neither a list nor an object")
            scopes.append((extension_id, scope_id, scope))
    return scopes


def scope_label(scope_id: str) -> str:
    """Say which scope a row is in when it is not the usual one."""

    return "" if scope_id == "general" else f" (scope `{scope_id}`)"


def generated_crate_repositories(
    scopes: list[tuple[str, str, dict]],
) -> tuple[list[tuple[str, str, str, str, str | None]], list[tuple[str, str, str]]]:
    """Read the generated crate repositories, scope by scope.

    Returns ((hub, extension, scope, generated crate repository, its sha256
    if it states one) for every row under a hub of its own scope, and
    (extension, scope, error) for every row of a crate scope that is under
    none).

    crate_universe names the repository of one crate `<hub>__<crate>-<version>`.
    Each scope is read on its own, and no row of one scope may stand in for a
    row of another. This repository's module lock holds one scope per
    extension, `general`. That an extension can have more is Bazel's lockfile
    format, not this repository's lock: an extension declared to depend on
    the operating system or the architecture (`os_dependent`,
    `arch_dependent`) is recorded once per platform, under a key that names
    the platform, and the same repository names can then be in each.
    """

    rows: list[tuple[str, str, str, str, str | None]] = []
    errors: list[tuple[str, str, str]] = []
    for extension_id, scope_id, scope in scopes:
        specs = scope.get("generatedRepoSpecs", {})
        if not is_crate_scope(extension_id, specs):
            continue
        hubs = crate_hubs(specs)
        for repo, spec in specs.items():
            if repo in hubs:
                continue
            hub = next((name for name in hubs if repo.startswith(f"{name}__")), None)
            if hub is None:
                errors.append(
                    (
                        extension_id,
                        scope_id,
                        f"generated repository `{repo}` is under no crate repository its scope "
                        f"records{scope_label(scope_id)}",
                    )
                )
                continue
            rows.append(
                (hub, extension_id, scope_id, repo, spec.get("attributes", {}).get("sha256"))
            )
    return rows, errors


class Unparsed(Exception):
    """A parser stopped short of a syntax error; the message says where, in this check's words."""


def parsed_toml(text: str) -> dict:
    """Parse TOML. A syntax error is the parser's own; the two other ways it stops are `Unparsed`."""

    try:
        return tomllib.loads(text)
    except RecursionError:
        raise Unparsed(NESTED_TOO_DEEP) from None
    except tomllib.TOMLDecodeError:
        raise
    except ValueError as error:
        # An integer of more digits than Python converts: well-formed TOML.
        raise Unparsed(f"it holds a value the TOML parser does not convert ({error})") from None


class LockfileUnreadable(Exception):
    """A file is TOML and cannot be read as a Cargo lockfile; the message says why."""


def cargo_lockfile_packages(path: pathlib.Path) -> dict[str, set[str]]:
    """Map `<crate>-<version>`, as crate_universe writes it, -> the checksums the lockfile holds for it."""

    packages: dict[str, set[str]] = {}
    text = path.read_text(encoding=ENCODING)
    try:
        table = parsed_toml(text).get("package", [])
    except Unparsed as error:
        raise LockfileUnreadable(str(error)) from None
    if not isinstance(table, list) or not all(isinstance(package, dict) for package in table):
        raise LockfileUnreadable("`package` is not an array of tables")
    for package in table:
        name, version = package.get("name"), package.get("version")
        if not isinstance(name, str) or not isinstance(version, str):
            continue
        # A repository name cannot hold `+`; crate_universe writes `-` for it.
        checksums = packages.setdefault(f"{name}-{version.replace('+', '-')}", set())
        if isinstance(package.get("checksum"), str):
            checksums.add(package["checksum"])
    return packages


def foreign_generated_rows(
    root: pathlib.Path, scopes: list[tuple[str, str, dict]], crate_lockfiles: dict[str, str]
) -> tuple[list[tuple[str, str, str]], list[str], int]:
    """Generated crate repositories that their repository's Cargo lockfile does not hold.

    Returns (the foreign rows, each as (extension, scope, its line); the
    Cargo lockfiles that could not be read; the number of rows read). The
    two are kept apart: rows of a lockfile that cannot be read were not
    judged (status 1), which is another refusal than a row the lockfile does
    not hold (status 3). A lockfile whose `package` is no array of tables is
    one that cannot be read, also when that value is empty: its rows are not
    called foreign.
    """

    rows, errors = generated_crate_repositories(scopes)
    unreadable: list[str] = []
    packages_of: dict[str, dict[str, set[str]] | None] = {}
    # Two rows can differ only in that one states no checksum; None does not
    # order against a string.
    for hub, extension_id, scope_id, repo, digest in sorted(
        rows, key=lambda row: (*row[:4], row[4] or "")
    ):
        lockfile = crate_lockfiles.get(hub)
        # A repository without a readable lockfile is refused elsewhere.
        if lockfile is None:
            continue
        if lockfile not in packages_of:
            try:
                packages_of[lockfile] = cargo_lockfile_packages(root / lockfile)
            except FileNotFoundError:
                packages_of[lockfile] = None
                unreadable.append(
                    f"{lockfile}: Cargo lockfile of crate repository `{hub}` does not exist"
                )
            # ValueError: not TOML, not UTF-8, or a name MODULE.bazel gives
            # that cannot be a path. LockfileUnreadable: this check's own
            # words (the shape of `package`, or where the parser stopped).
            except (OSError, ValueError, LockfileUnreadable) as error:
                packages_of[lockfile] = None
                unreadable.append(
                    f"{lockfile}: Cargo lockfile of crate repository `{hub}` cannot be read: {error}"
                )
        packages = packages_of[lockfile]
        if packages is None:
            continue
        checksums = packages.get(repo[len(hub) + 2 :])
        if checksums is None:
            errors.append(
                (
                    extension_id,
                    scope_id,
                    f"crate repository `{repo}` has no row in {lockfile}{scope_label(scope_id)}",
                )
            )
        elif digest is not None and checksums and digest not in checksums:
            errors.append(
                (
                    extension_id,
                    scope_id,
                    f"crate repository `{repo}`: sha256 {digest[:12]} is not the checksum "
                    f"{lockfile} holds ({', '.join(sorted(c[:12] for c in checksums))})"
                    f"{scope_label(scope_id)}",
                )
            )
    return errors, unreadable, len(rows)


def recorded_main_repo_files(
    scopes: list[tuple[str, str, dict]],
) -> tuple[dict[str, set[str]], dict[tuple[str, str], list[tuple[str, str]]]]:
    """The main-repo file inputs the module lock records.

    Returns (repo-relative path -> every sha256 recorded for it; (extension,
    scope) -> the (path, sha256) records of that scope). A file can be
    recorded more than once (by two scopes, or by two extensions); each
    record is held to the file, none stands in for another. The second map
    says whose record a digest is: an input that does not match is an input
    of the scopes that record it, and of no other.
    """

    recorded: dict[str, set[str]] = {}
    recorders: dict[tuple[str, str], list[tuple[str, str]]] = {}
    for extension_id, scope_id, scope in scopes:
        inputs = scope.get("recordedInputs", [])
        entries = inputs.values() if isinstance(inputs, dict) else inputs
        for entry in entries:
            if not isinstance(entry, str) or not entry.startswith(MAIN_REPO_FILE_PREFIX):
                continue
            body = entry[len(MAIN_REPO_FILE_PREFIX) :]
            path, _, digest = body.partition(" ")
            # A string that no file name can be would raise where the file
            # is read; it is refused here, as a module lock that cannot be read.
            reason = "it holds a NUL character" if "\x00" in path else None
            try:
                os.fsencode(path)
            except UnicodeEncodeError:
                reason = "it holds a character that a file name cannot hold"
            if reason is not None:
                raise LockRefused(
                    f"module extension {extension_id!r}, scope {scope_id!r}: the recorded input "
                    f"{path!r} cannot be a path ({reason})"
                )
            recorded.setdefault(path, set()).add(digest)
            recorders.setdefault((extension_id, scope_id), []).append((path, digest))
    return recorded, recorders


class WorkspaceUnreadable(Exception):
    """The root Cargo.toml cannot be read as a workspace manifest; the message says why."""


class MembersUnreadable(Exception):
    """The members a `workspace.members` pattern names cannot be found; the message says why."""


def is_member_pattern(text: str) -> bool:
    """Whether a `workspace.members` entry, or one part of it, holds a wildcard (`*`, `?`, `[`)."""

    return any(character in text for character in "*?[")


def member_manifests(root: pathlib.Path, pattern: str) -> list[str]:
    """The manifests of the members that a `workspace.members` pattern matches."""

    parts = pathlib.PurePosixPath(pattern).parts
    if pathlib.PurePosixPath(pattern).is_absolute():
        raise MembersUnreadable(f"the member pattern {pattern!r} is not relative")
    wildcard_parts = [index for index, part in enumerate(parts) if is_member_pattern(part)]
    if wildcard_parts != [len(parts) - 1] or "**" in parts[-1]:
        # Such a pattern is matched through directories no handler here
        # reads: matching it in part would call unread members checked.
        raise MembersUnreadable(
            f"the member pattern {pattern!r} has a wildcard before its last part, or `**`; "
            "this check reads a pattern with one wildcard part, its last"
        )
    try:
        # pathlib's glob passes over a directory it may not list without a
        # word, and the members under it with it. Ask for the listing here,
        # so that such a directory is a refusal.
        os.listdir(root.joinpath(*parts[:-1]))
        matches = sorted(root.glob(pattern))
    except (FileNotFoundError, NotADirectoryError):
        return []
    except (NotImplementedError, ValueError) as error:
        raise MembersUnreadable(
            f"the member pattern {pattern!r} cannot be matched: {error}"
        ) from None
    except OSError as error:
        raise MembersUnreadable(
            f"the directory that the member pattern {pattern!r} names cannot be listed: "
            f"{error.strerror or error}"
        ) from None
    manifests: list[str] = []
    for path in matches:
        member = path.relative_to(root).as_posix()
        try:
            # Whether the member has a manifest. A test that answers "no"
            # for a directory that may not be searched would pass over it.
            (path / "Cargo.toml").stat()
        except (FileNotFoundError, NotADirectoryError):
            continue
        except OSError as error:
            raise MembersUnreadable(
                f"the member directory {member!r} cannot be searched: {error.strerror or error}"
            ) from None
        manifests.append(f"{member}/Cargo.toml")
    return manifests


def workspace_input_files(root: pathlib.Path) -> list[str]:
    """Workspace files crate_universe must have recorded: root manifest, lock, members."""

    try:
        text = (root / "Cargo.toml").read_text(encoding=ENCODING)
    except FileNotFoundError:
        raise WorkspaceUnreadable("it does not exist") from None
    except OSError as error:
        raise WorkspaceUnreadable(f"it cannot be read: {error.strerror or error}") from None
    except UnicodeDecodeError as error:
        raise WorkspaceUnreadable(f"it is not UTF-8 text: {error}") from None
    # Each way the parser stops has its own words: a file that is well formed
    # and holds a value the parser does not convert is not called "not TOML".
    try:
        manifest = parsed_toml(text)
    except Unparsed as error:
        raise WorkspaceUnreadable(str(error)) from None
    except tomllib.TOMLDecodeError as error:
        raise WorkspaceUnreadable(
            f"it is not TOML; a merge can leave conflict markers in it: {error}"
        ) from None
    workspace = manifest.get("workspace")
    if not isinstance(workspace, dict):
        raise WorkspaceUnreadable("it has no [workspace] table")
    members = workspace.get("members", [])
    if not isinstance(members, list) or not all(isinstance(member, str) for member in members):
        raise WorkspaceUnreadable("`workspace.members` is not a list of strings")
    required = ["Cargo.toml", "Cargo.lock"]
    for member in members:
        if is_member_pattern(member):
            required.extend(member_manifests(root, member))
        else:
            required.append(f"{member}/Cargo.toml")
    return required


def main() -> int:
    # Every line this check prints can name a path. A stream would raise on
    # a character its encoding cannot write (a path the locale cannot
    # encode); both write such a character as an escape instead. Standard
    # error does so by default; standard output, which gets the accepted
    # line, does not.
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(errors="backslashreplace")

    if len(sys.argv) not in (2, 3, 4):
        print(
            "Usage: check_bazel_module_lock_inputs.py REPO_ROOT "
            "[MODULE_LOCK_PATH [MODULE_BAZEL_PATH]]",
            file=sys.stderr,
        )
        return USAGE

    root = pathlib.Path(sys.argv[1])
    lock_path = pathlib.Path(sys.argv[2]) if len(sys.argv) >= 3 else root / "MODULE.bazel.lock"
    module_path = pathlib.Path(sys.argv[3]) if len(sys.argv) == 4 else root / "MODULE.bazel"

    # The module lock itself. A file that cannot be read as one ends the
    # check here (status 1): nothing below could be judged.
    restore = (
        "  Nothing else was checked. Put back a module lock that an evaluation wrote "
        "(git restore --source=<commit> MODULE.bazel.lock), then: make buildbuddy-lock-update"
    )
    try:
        text = lock_path.read_text(encoding=ENCODING)
        try:
            lock = json.loads(text, object_pairs_hook=reject_duplicate_keys)
        except RecursionError:
            raise LockRefused(NESTED_TOO_DEEP) from None
        except json.JSONDecodeError:
            raise
        except ValueError as error:
            # An integer of more digits than Python converts: valid JSON.
            raise LockRefused(
                f"it holds a value the JSON parser does not convert ({error})"
            ) from None
        scopes = extension_scopes(lock)
        recorded, recorders = recorded_main_repo_files(scopes)
    except FileNotFoundError:
        print(f"{lock_path}: module lockfile is missing", file=sys.stderr)
        print("  Restore it (git restore MODULE.bazel.lock), or write it: make buildbuddy-lock-update", file=sys.stderr)
        return REFUSED
    except json.JSONDecodeError as error:
        print(f"{lock_path}: module lockfile is not valid JSON: {error}", file=sys.stderr)
        print(restore, file=sys.stderr)
        return REFUSED
    except UnicodeDecodeError as error:
        # Its own words, as for a root manifest that is not UTF-8.
        print(f"{lock_path}: module lockfile is not UTF-8 text: {error}", file=sys.stderr)
        print(restore, file=sys.stderr)
        return REFUSED
    except LockRefused as error:
        print(f"{lock_path}: cannot be read as a module lock: {error}", file=sys.stderr)
        print(restore, file=sys.stderr)
        return REFUSED
    except OSError as error:
        print(f"{lock_path}: module lockfile cannot be read: {error.strerror or error}", file=sys.stderr)
        print("  Nothing else was checked. It has to be a file this check can read.", file=sys.stderr)
        return REFUSED

    if not recorded:
        print(f"{lock_path}: records no main-repo file inputs", file=sys.stderr)
        print(
            "  crate_universe records every workspace manifest; an empty set means "
            "this check can no longer see staleness.",
            file=sys.stderr,
        )
        print("  Write the module lock anew: make buildbuddy-lock-update", file=sys.stderr)
        return REFUSED

    # From here on nothing ends the check early. What cannot be read is
    # refused in its own lines (`not_read`, status 1), what can still be
    # judged is judged, and a judgment that the lock does not record the
    # workspace as it is decides the status whatever else is refused (4).
    not_read: list[str] = []

    # The recorded inputs against their files. A file that is not there was
    # judged: the lock records what does not exist (also when a part of its
    # path is a file, not a directory). A file that is there and cannot be
    # read was not judged, and is not called out of date.
    stale: list[str] = []
    # What each recorded file is on disk: its digest, or None where it does
    # not exist. A file that could not be read has no entry.
    on_disk: dict[str, str | None] = {}
    for relative_path, digests in sorted(recorded.items()):
        candidate = root / relative_path
        try:
            actual = hashlib.sha256(candidate.read_bytes()).hexdigest()
        except (FileNotFoundError, NotADirectoryError):
            on_disk[relative_path] = None
            stale.append(f"{relative_path}: recorded as an extension input but no longer exists")
            continue
        except OSError as error:
            not_read.append(
                f"{candidate}: recorded as an extension input, and it cannot be read "
                f"({error.strerror or error}), so whether its record matches it was not judged.\n"
                "  It has to be a file this check can read."
            )
            continue
        on_disk[relative_path] = actual
        for digest in sorted(digests):
            if actual != digest:
                stale.append(f"{relative_path}: recorded {digest[:12]}, on disk {actual[:12]}")
    # The scopes one of whose OWN records does not match the tree. A record
    # that does not match is an input of the scopes that hold it; what it
    # makes a refresh do is said of those scopes only.
    stale_scopes = {
        scope
        for scope, records in recorders.items()
        if any(path in on_disk and on_disk[path] != digest for path, digest in records)
    }

    # What the lock has to record. The root manifest and the root lockfile
    # always; the member manifests as far as the members can be found.
    root_files = [path for path in ("Cargo.toml", "Cargo.lock") if path not in recorded]
    try:
        missing = [path for path in workspace_input_files(root) if path not in recorded]
    except WorkspaceUnreadable as error:
        missing = root_files
        not_read.append(
            f"{root / 'Cargo.toml'}: the root manifest cannot be read as a workspace manifest "
            f"({error}), so the member manifests the module lock has to record were not checked.\n"
            "  It has to be a workspace manifest this check can read."
        )
    except MembersUnreadable as error:
        missing = root_files
        not_read.append(
            f"{root / 'Cargo.toml'}: the members of the workspace cannot be found ({error}), so "
            "the member manifests the module lock has to record were not checked.\n"
            "  Each `workspace.members` pattern has to be relative with one wildcard part, its "
            "last, and each directory it names one this check can list and search."
        )

    # The crate repositories MODULE.bazel declares.
    crate_lockfiles: dict[str, str] = {}
    unlocked: list[str] = []
    unread_recorded: list[str] = []
    unrecorded_locks: list[str] = []
    try:
        module_text = module_path.read_text(encoding=ENCODING)
    except FileNotFoundError:
        not_read.append(
            f"{module_path}: module file is missing, so no crate repository was checked.\n"
            "  Restore it: git restore MODULE.bazel"
        )
    except (OSError, UnicodeDecodeError) as error:
        reason = (error.strerror or error) if isinstance(error, OSError) else "it is not UTF-8"
        not_read.append(
            f"{module_path}: module file cannot be read as text ({reason}), so no crate "
            "repository was checked.\n"
            "  It has to be a text file this check can read."
        )
    else:
        crate_lockfiles, unlocked, names_read = crate_repository_lockfiles(module_text)
        recorded_hubs = recorded_crate_repositories(scopes)
        # A crate repository the lock records and this check did not read
        # here is a list of its own: neither the heading nor the advice for a
        # repository without a lockfile covers its second case.
        for name in sorted(recorded_hubs - names_read):
            unread_recorded.append(
                f"{lock_path.name} records crate repository `{name}`, which this check did not read "
                "in MODULE.bazel: its call is in a form this check cannot read, or MODULE.bazel "
                "does not declare it; which of the two was not judged"
            )
        unrecorded_locks = [
            f"{path}: Cargo lockfile of crate repository `{name}` is not recorded as an extension input"
            for name, path in sorted(crate_lockfiles.items())
            if path not in recorded and path not in missing
        ]
        unrecorded_locks += [
            f"crate repository `{name}` is declared in MODULE.bazel, but the module lock records no such repository"
            for name in sorted(names_read - recorded_hubs)
        ]

    # The generated rows against the Cargo lockfiles.
    foreign_rows, unreadable_lockfiles, generated = foreign_generated_rows(
        root, scopes, crate_lockfiles
    )
    out_of_date = bool(stale or missing or unrecorded_locks)
    # A part of the check was not made: what holds only when every part was
    # made is not said of the rows beside it. Each of the four leaves rows
    # unjudged or inputs unread.
    partial = bool(not_read or unlocked or unread_recorded or unreadable_lockfiles)

    for error in not_read:
        print(error, file=sys.stderr)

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

    if unread_recorded:
        print(
            f"{module_path}: the module lock records a crate repository that this check did not read here:",
            file=sys.stderr,
        )
        for error in unread_recorded:
            print(f"  - {error}", file=sys.stderr)
        print("", file=sys.stderr)
        print("What it needs depends on which of the two it is. A call has to be written as", file=sys.stderr)
        print("`crate.from_cargo(` or `crate.from_specs(` at the start of a line, one attribute per line,", file=sys.stderr)
        print("closed by `)` at the start of a line. A repository that MODULE.bazel does not declare", file=sys.stderr)
        print("needs a module lock written for MODULE.bazel as it is: make buildbuddy-lock-update", file=sys.stderr)

    if out_of_date:
        print(f"{lock_path} is out of date:", file=sys.stderr)
        for error in stale:
            print(f"  - {error}", file=sys.stderr)
        for path in missing:
            print(f"  - {path}: workspace file is not recorded as an extension input", file=sys.stderr)
        for error in unrecorded_locks:
            print(f"  - {error}", file=sys.stderr)
        # What the refresh does for rows the lockfiles do not account for
        # depends on whether it evaluates the extension of the rows' own
        # scope. That is judged for one kind of scope only: `general`, with a
        # recorded input of its own that does not match the tree. An input
        # that only another extension or another scope records says nothing
        # of this scope, and which of the other scopes (one per platform) a
        # refresh evaluates this check does not know.
        rows_evaluated = [
            line
            for extension_id, scope_id, line in foreign_rows
            if scope_id == "general" and (extension_id, scope_id) in stale_scopes
        ]
        rows_unjudged = [
            line
            for extension_id, scope_id, line in foreign_rows
            if not (scope_id == "general" and (extension_id, scope_id) in stale_scopes)
        ]
        if rows_evaluated:
            print("It also generates rows that the Cargo lockfiles do not account for (list A):", file=sys.stderr)
            for line in rows_evaluated:
                print(f"  - {line}", file=sys.stderr)
        if rows_unjudged:
            print("It also generates rows that the Cargo lockfiles do not account for (list B):", file=sys.stderr)
            for line in rows_unjudged:
                print(f"  - {line}", file=sys.stderr)
        print("", file=sys.stderr)
        if foreign_rows:
            print('For the lines under "is out of date":', file=sys.stderr)
        print("Refresh with: make buildbuddy-lock-update", file=sys.stderr)
        print("Then stage MODULE.bazel.lock (and tools/bazel/meerkat_live_crates.Cargo.lock when", file=sys.stderr)
        print("the refresh changed it). Bazel refuses stale module locks in", file=sys.stderr)
        print("error mode, which is every BuildBuddy release-binary lane.", file=sys.stderr)
        if rows_evaluated:
            print("For list A: these rows are in a `general` scope, and an input that this scope itself", file=sys.stderr)
            print("records does not match the tree. The refresh evaluates the extension of such a scope,", file=sys.stderr)
            print("and an evaluation writes its generated rows anew.", file=sys.stderr)
        if rows_unjudged:
            print("For list B: whether the refresh evaluates the extension of these rows' scope, and with", file=sys.stderr)
            print("it writes them anew, was not judged. No input that their scope itself records was found", file=sys.stderr)
            print("to differ, or their scope is not `general` and which scopes a refresh evaluates is not", file=sys.stderr)
            print("known to this check.", file=sys.stderr)
            print("The refresh ends with this check, which refuses rows that are still there.", file=sys.stderr)
    elif foreign_rows:
        print(
            f"{lock_path} generates rows that the Cargo lockfiles do not account for:",
            file=sys.stderr,
        )
        for _extension_id, _scope_id, line in foreign_rows:
            print(f"  - {line}", file=sys.stderr)
        print("", file=sys.stderr)
        if partial:
            print("Something else is refused with them (its lines are above or below), and a part of", file=sys.stderr)
            print("this check was not made. What would put these rows right was not judged.", file=sys.stderr)
        else:
            # What this check judged: the workspace files the lock records.
            # What Bazel also holds an evaluation to is named, not judged.
            print("Every workspace file the module lock records matches the tree. While nothing else that", file=sys.stderr)
            print("Bazel recorded for the crate extension differs either (its other inputs, the extension's", file=sys.stderr)
            print("code, its use in MODULE.bazel), the refresh changes nothing in the module lock, and", file=sys.stderr)
            print("Bazel takes this module lock as it stands, whatever its generated rows name.", file=sys.stderr)
            print("A module lock changed as text, by hand or by a merge of two versions of it, can hold such", file=sys.stderr)
            print("rows. Put back a module lock that an evaluation wrote, then refresh:", file=sys.stderr)
            print("  git restore --source=<commit> MODULE.bazel.lock", file=sys.stderr)
            print("  make buildbuddy-lock-update", file=sys.stderr)
            print("<commit>: one whose module lock an evaluation wrote, such as the commit this branch", file=sys.stderr)
            print("started from, a parent of a merge that changed the file, or origin/main.", file=sys.stderr)
            print("Where something Bazel recorded for the extension differs between that commit and this", file=sys.stderr)
            print("tree, the refresh evaluates the extension; where nothing does, that commit's module lock", file=sys.stderr)
            print("is already the right one.", file=sys.stderr)

    if unreadable_lockfiles:
        print(
            f"{lock_path}: a Cargo lockfile that a crate repository names cannot be read,"
            " so its generated rows were not checked:",
            file=sys.stderr,
        )
        for error in unreadable_lockfiles:
            print(f"  - {error}", file=sys.stderr)
        print("", file=sys.stderr)
        print("It has to be a Cargo lockfile this check can read.", file=sys.stderr)

    if out_of_date:
        return OUT_OF_DATE
    if partial:
        return REFUSED
    if foreign_rows:
        return FOREIGN_ROWS_ONLY

    print(
        f"{lock_path}: {len(recorded)} recorded workspace inputs match on-disk content; "
        f"{generated} generated crate repositories are rows of their Cargo lockfiles"
    )
    return ACCEPTED


if __name__ == "__main__":
    raise SystemExit(main())
