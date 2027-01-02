#!/usr/bin/env python3
"""The parts of a crate's unit-test build (ci/meerkat-meta-unit-parts.json).

A crate's library test binary is one rustc of the whole crate with every unit
test, and that compile's memory grows with the crate. For a crate whose lib
test no longer fits a hosted runner with margin, the CI planner
(scripts/ci-cargo-lanes.mjs, UNIT_SPLIT_PACKAGES) runs the unit rows in parts:
a part row builds with `<split feature>,<part feature>N` and compiles the
unit-test modules of part N plus the test code every part needs.

A test module is a `mod` of the library with a `cfg` attribute that holds
only in a test build (`#[cfg(test)]`, `#[cfg(all(test, unix))]`), whatever
other attributes, comments and blank lines stand between that attribute and
the `mod` line. The outermost one is the unit this tool assigns: a module
declared inside a test module belongs to it. A test module of part N carries
a part attribute, a line of its own among its attributes, which `apply`
writes under the test attribute:

    #[cfg(test)]
    #[cfg(any(not(feature = "unit-split"), feature = "unit-part-N"))]
    mod my_tests;

so a build without the split feature and a build with every feature compile
every test, and the test attribute stays what every reader of the source
knows a test module by. A module with no part attribute is in every part.
A test module that holds no test (test support) is never assigned: it is
counted with the modules of every part. For voice and extension-state tests and their helpers, apply adds the
corresponding unit-voice or unit-extension feature to the same any().
Numbered ownership remains unchanged. See meta/CONTRIBUTING.md for the numbered fallback and refresh.

Only a test build reads a test module's files: the compiler does not look
for the file of a `mod` that its cfg leaves out. So the crate's package
leaves them out. With `package_manifest` in the list, this tool checks that
the manifest's `[package] exclude` leaves out every file of the library's
test modules, but the ones `packaged_test_files` states with the reason the
package needs them, and nothing that a build reads. The list names
patterns, so a new test module file with a usual name (`a_tests.rs`, a file
in a `tests` directory) is covered as it stands; for a file no pattern
covers `apply` writes a line. A manifest that `apply` rewrote is a changed
input of the Bazel module lock (`make buildbuddy-lock-update`).

    unit-test-parts.py check     the tree is consistent and matches the list
    unit-test-parts.py apply     assign what is unassigned, write gates + list
                                 and the package's exclude list
    unit-test-parts.py apply --rebalance
                                 forget the current parts and assign afresh
    unit-test-parts.py plan      print what apply would do, change nothing
    unit-test-parts.py voice-eligible  use the numbered parts on failure
    unit-test-parts.py voice-inventory LIST...  inspect an archived numbered union
    unit-test-parts.py voice-refresh   rebuild the inventory from fresh nextest lists
    unit-test-parts.py voice-verify LIST  compare the voice harness to it
    The same commands with extension- use the extension-state inventory.
    unit-test-parts.py filter N  print the nextest filter of part N's row
                                 (nothing for the first part), from the list

Rules (check fails on each; apply restores the first six, but it renames no
file):
  - a module that names a gated module (`super::NAME`, `NAME::item`, ...) is
    gated to the same part: a part's build leaves the other parts' modules
    out, so a use from another part or from ungated code would not compile;
  - a test module named from code outside every test module, and whatever it
    names, stays ungated; so does a module named by `shared_min_users` or
    more other test modules (shared test support), so its users need not
    share one part, and an ungated module that modules of more than one
    part name: to gate it, apply would have to pull those modules, and the
    ones they name, into one part;
  - the ungated test modules and the test support modules stay under
    `ungated_lines_budget` lines: they compile in every part. A new test
    module may stay ungated while it fits; past the budget, `apply` assigns
    the unassigned ones to the lightest part;
  - the list's `modules` are exactly the gated modules by part. The planner
    runs a part after the first with a filter on its own modules (the first
    part runs everything it compiles), so each test runs in one part;
  - a line outside a comment that names the split feature or a part feature
    is the part attribute of an outermost test module of the library (a line
    of its own among the module's attributes) or a line of the crate root's
    lint attribute: a part attribute this tool cannot attach to such a module
    would compile in one part and be in no later part's filter;
  - the package's exclude list leaves out every file of a test module of the
    library, its own and the ones declared inside it, whatever its test
    attribute says beside `test`, by a pattern or by a line of its own, and
    no Rust source that a build reads: a build of the package would not find
    that one. A source a build reads whose name a pattern matches is
    renamed, or listed as `!path` after the pattern;
  - no code outside a test module includes a file the package leaves out
    (`include_str!` and its kin, wherever they stand), and no bin target
    loads a test module file as a module of its own: state such a test
    module file in `packaged_test_files`. An include there needs one string
    written out, except for `include_bytes!(concat!(env!("OUT_DIR"), "/NAME"))`.
    Cargo provides that build output outside the package. NAME must start
    with an ASCII letter or digit and contain only ASCII letters, digits,
    dots, dashes and underscores;
  - every `mod` of the crate is read. check, plan and apply stop on a module
    declared inside a macro or a block, a `mod NAME;` that resolves to no
    file or to a file another `mod` loads, a source file no `mod` reaches, a
    module that an inner attribute or a `cfg_attr` makes test-only, and a
    test attribute that shares a line with other code: a test module this
    tool does not read would compile in every part, counted nowhere.

Assignment is sticky: a gated module keeps its part while that is
consistent; an unassigned group goes to the lightest part. The assignment
is repeated on its own result until it rests, so one run of apply leaves
nothing for a second.
References are found by name, without expanding macros: a use this misses is
a compile error of a part build, and a name matched by accident only keeps
two modules together. A bare `NAME::` is read in the scope it stands in:
where the file, or the inline module around the line, declares a module
NAME of its own, the name is that module's and no use of another. A name in
the braces of a `use`, or on a later line of one, is not bare: it continues
the path before it and is read as a use.
Test-only items that are no modules (a `#[cfg(test)]` function or impl
beside product code, a test function outside every test module) compile in
every part and are not counted.
"""
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LIST = os.path.join(ROOT, "ci", "meerkat-meta-unit-parts.json")

VOICE_NAMES = ("console_voice", "gateway_openai_live_registration")


SELECTORS = {"voice": VOICE_NAMES, "extension": ("extension_", "document_mcp_child_supply")}


def name_matches(lane, name):
    return any(fragment in name for fragment in SELECTORS[lane])


WORD = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
INCLUDES = ("include", "include_str", "include_bytes")
# One token of Rust source. The order matters: a raw or prefixed literal
# before the word its prefix would be, a character before a lifetime.
TOKEN = re.compile(
    r"(?P<newline>\n)"
    r"|(?P<space>[ \t\r]+)"
    r"|(?P<comment>//[^\n]*)"
    r"|(?P<block>/\*)"
    r"|(?P<raw>(?:br|cr|r)#*\")"
    r"|(?P<rawword>r#[A-Za-z_][A-Za-z0-9_]*)"
    r"|(?P<string>[bc]?\"(?:[^\"\\]|\\.)*\")"
    r"|(?P<char>b?'(?:\\[^\n][^'\n]*|[^\\'\n])')"
    r"|(?P<lifetime>'[A-Za-z_][A-Za-z0-9_]*)"
    r"|(?P<word>[A-Za-z_\u0080-\U0010ffff][A-Za-z0-9_\u0080-\U0010ffff]*)"
    r"|(?P<number>[0-9][0-9A-Za-z_]*)"
    r"|(?P<punct>.)",
    re.S,
)
OPEN = {"(": ")", "[": "]", "{": "}"}
CLOSE = {")": "(", "]": "[", "}": "{"}
KINDS = {"rawword": "word", "raw": "string", "char": "string", "number": "string"}


def lex(text, where):
    """The tokens of Rust source, (kind, text, first line, last line), comments left out.

    Lines are indexes. Kinds: word, string (every literal), lifetime, punct.
    """
    out = []
    at = 0
    end = len(text)
    line = 0
    while at < end:
        found = TOKEN.match(text, at)
        kind = found.lastgroup
        stop = found.end()
        if kind == "newline":
            line += 1
        elif kind == "block":
            depth = 1
            while depth:
                opened = text.find("/*", stop)
                closed = text.find("*/", stop)
                if closed < 0:
                    raise SystemExit(f"unit-test-parts: {where}:{line + 1} opens a comment that never closes")
                if 0 <= opened < closed:
                    depth += 1
                    stop = opened + 2
                else:
                    depth -= 1
                    stop = closed + 2
            line += text.count("\n", at, stop)
        elif kind not in ("space", "comment"):
            if kind == "raw":
                close = '"' + "#" * found.group().count("#")
                closed = text.find(close, stop)
                if closed < 0:
                    raise SystemExit(f"unit-test-parts: {where}:{line + 1} opens a raw string that never closes")
                stop = closed + len(close)
            last = line + text.count("\n", at, stop)
            out.append((KINDS.get(kind, kind), text[at:stop], line, last))
            line = last
        at = stop
    return out


def partners(tokens, where):
    """The index of the delimiter that closes, or opens, each delimiter."""
    match = {}
    stack = []
    for index, (kind, text, line, _last) in enumerate(tokens):
        if kind != "punct":
            continue
        if text in OPEN:
            stack.append(index)
        elif text in CLOSE:
            if not stack or tokens[stack[-1]][1] != CLOSE[text]:
                raise SystemExit(f"unit-test-parts: {where}:{line + 1} closes a delimiter that is not open")
            match[index] = stack.pop()
            match[match[index]] = index
    if stack:
        raise SystemExit(f"unit-test-parts: {where}:{tokens[stack[-1]][2] + 1} opens a delimiter that never closes")
    return match


def cargo_output_bytes(tokens, start, close):
    """Recognize only a byte asset directly under Cargo's output directory."""
    if start >= 2 and tokens[start - 2][1] == tokens[start - 1][1] == ":":
        return False
    match [token[1] for token in tokens[start:close + 1]]:
        case ["include_bytes", "!", "(", "concat", "!", "(", "env", "!", "(", '"OUT_DIR"', ")", ",", name, ")", ")"]:
            return re.fullmatch(r'"/[A-Za-z0-9][A-Za-z0-9._-]*"', name) is not None
    return False


def predicate(tokens, lo, hi, match):
    """The cfg predicate in tokens[lo:hi]: ("name", NAME), ("call", NAME, [arguments]) or ("other",)."""
    if lo < hi and tokens[lo][0] == "word":
        if lo + 1 == hi:
            return ("name", tokens[lo][1])
        if tokens[lo + 1][1] == "(" and match.get(lo + 1) == hi - 1:
            arguments = []
            start = lo + 2
            at = start
            while at < hi - 1:
                if tokens[at][0] == "punct" and tokens[at][1] in OPEN:
                    at = match[at] + 1
                    continue
                if tokens[at][0] == "punct" and tokens[at][1] == ",":
                    if at > start:
                        arguments.append(predicate(tokens, start, at, match))
                    start = at + 1
                at += 1
            if start < hi - 1:
                arguments.append(predicate(tokens, start, hi - 1, match))
            return ("call", tokens[lo][1], arguments)
    return ("other",)


def needs_test(pred):
    """Whether a cfg predicate can hold only in a test build."""
    if pred[0] == "name":
        return pred[1] == "test"
    if pred[0] == "call" and pred[1] == "all":
        return any(needs_test(argument) for argument in pred[2])
    if pred[0] == "call" and pred[1] == "any":
        return bool(pred[2]) and all(needs_test(argument) for argument in pred[2])
    return False


def names_test(pred):
    """Whether a cfg predicate names `test` at all."""
    if pred[0] == "name":
        return pred[1] == "test"
    return pred[0] == "call" and any(names_test(argument) for argument in pred[2])


class Source:
    """One source file: its `mod` items with their attributes, and its test attributes."""

    def __init__(self, tree, path, lines):
        where = tree.rel(path)
        self.lines = lines
        self.tokens = lex("\n".join(lines), where)
        self.match = partners(self.tokens, where)
        self.items = []    # the file's own `mod` items; an inline one holds its own
        self.inner = []    # the file's inner attributes
        self.blocked = []  # (line, why) of each `mod` this tool does not read
        self.tests = []    # the line of each test attribute
        self.includes = []  # (line, path as written) of each include!, include_str! and include_bytes! of one string
        self.unread_includes = []  # lines of includes that could read an unknown package path
        self.use_first = set()  # the line on which a `use` begins
        self.use_more = set()   # the lines a `use` runs on to after its first
        self.read(tree, 0, len(self.tokens), self.items, self.inner, None)
        self.read_includes()
        self.read_uses()

    def attribute(self, tree, sharp, bracket):
        """The attribute whose `#` is token `sharp` and whose `[` is token `bracket`."""
        tokens, match = self.tokens, self.match
        close = match[bracket]
        first, last = tokens[sharp][2], tokens[close][2]
        names = []
        at = bracket + 1
        while at < close and (tokens[at][0] == "word" or tokens[at][1] == ":"):
            if tokens[at][0] == "word":
                names.append(tokens[at][1])
            at += 1
        name = "::".join(names)
        found = {
            "name": name, "first": first, "last": last, "pred": None, "value": None, "applies": [], "part": None,
            # On lines of its own: a line can be written under it, and it can be removed with its line.
            "alone": (sharp == 0 or tokens[sharp - 1][3] != first) and (close + 1 == len(tokens) or tokens[close + 1][2] != last),
        }
        argument = at < close and tokens[at][1] == "(" and match[at] == close - 1
        if name == "cfg" and argument:
            found["pred"] = predicate(tokens, at + 1, close - 1, match)
        elif name == "cfg_attr" and argument:
            # cfg_attr(predicate, attribute, ...): the first word of each attribute it applies.
            fresh = False
            at += 1
            while at < close - 1:
                if tokens[at][0] == "punct" and tokens[at][1] in OPEN:
                    at = match[at]
                elif tokens[at][1] == ",":
                    fresh = True
                elif fresh:
                    found["applies"].append(tokens[at][1])
                    fresh = False
                at += 1
        elif name == "path" and at + 2 == close and tokens[at][1] == "=" and re.fullmatch(r'"[^"\\]*"', tokens[at + 1][1]):
            found["value"] = tokens[at + 1][1][1:-1]
        if first == last and found["alone"]:
            gated = tree.gated.match(self.lines[first])
            if gated:
                found["part"] = int(gated.group(2))
        elif found["alone"] and name == "cfg" and last - first in (4, 5):
            # Rustfmt puts each extra feature of a restricted gate on its own line.
            indent = re.match(r"^\s*", self.lines[first]).group()
            gate = "\n".join(line.removeprefix(indent) for line in self.lines[first:last + 1])
            found["part"] = tree.multi_gates.get(gate)
        return found

    def read(self, tree, lo, hi, items, inner, blocked):
        """Read tokens[lo:hi]: a module's body, or (`blocked` says which) a group inside a macro or a block."""
        tokens, match = self.tokens, self.match
        at = lo
        if blocked is None:
            while at + 2 < hi and tokens[at][1] == "#" and tokens[at + 1][1] == "!" and tokens[at + 2][1] == "[":
                inner.append(self.attribute(tree, at, at + 2))
                at = match[at + 2] + 1
        while at < hi:
            kind, text = tokens[at][0], tokens[at][1]
            if kind == "punct" and text in OPEN:
                before = tokens[at - 1][1] if at else ""
                if text == "[" and before == "#":
                    name = self.attribute(tree, at - 1, at)["name"]
                    if name == "test" or name.endswith("::test"):
                        self.tests.append(tokens[at - 1][2])
                elif not (text == "[" and before == "!" and at >= 2 and tokens[at - 2][1] == "#"):
                    macro = before == "!" or (at >= 3 and tokens[at - 1][0] == "word" and tokens[at - 2][1] == "!" and tokens[at - 3][1] == "macro_rules")
                    self.read(tree, at + 1, match[at], items, inner, "a macro" if macro or blocked == "a macro" else "a block")
                at = match[at] + 1
            elif kind == "word" and text == "mod":
                at = self.module(tree, at, items, blocked)
            else:
                at += 1

    def read_includes(self):
        """Every include of the file, wherever it stands: in an item, in an attribute, in a macro."""
        tokens, match = self.tokens, self.match
        for at in range(len(tokens) - 2):
            if tokens[at][0] != "word" or tokens[at][1] not in INCLUDES or tokens[at + 1][1] != "!":
                continue
            if tokens[at + 2][0] != "punct" or tokens[at + 2][1] not in OPEN:
                continue
            inside = tokens[at + 3:match[at + 2]]
            # One string, and after it at most the comma that closes a path laid out on a line of its own.
            written = bool(inside) and inside[0][0] == "string" and re.fullmatch(r'"[^"\\]*"', inside[0][1])
            if written and (len(inside) == 1 or (len(inside) == 2 and inside[1][1] == ",")):
                self.includes.append((tokens[at][2], inside[0][1][1:-1]))
            elif not cargo_output_bytes(tokens, at, match[at + 2]):
                self.unread_includes.append(tokens[at][2])

    def read_uses(self):
        """The lines of each `use` declaration: the one it begins on, and the ones it runs on to."""
        tokens, match = self.tokens, self.match
        at = 0
        while at < len(tokens):
            # `use<..>` in a bound is no declaration.
            if tokens[at][0] == "word" and tokens[at][1] == "use" and at + 1 < len(tokens) and tokens[at + 1][1] != "<":
                end = at + 1
                while end < len(tokens) and tokens[end][1] != ";":
                    if tokens[end][0] == "punct" and tokens[end][1] in OPEN:
                        # The braces of a use tree follow `::` or the keyword; any other group ends the reading.
                        if tokens[end][1] != "{" or not (tokens[end - 1][1] == ":" or end - 1 == at):
                            break
                        end = match[end]
                    end += 1
                last = tokens[min(end, len(tokens) - 1)][3]
                self.use_first.add(tokens[at][2])
                self.use_more.update(range(tokens[at][2] + 1, last + 1))
                at = end
            at += 1

    def module(self, tree, at, items, blocked):
        """The `mod` at token `at`; returns the token to read on from."""
        tokens, match = self.tokens, self.match
        line = tokens[at][2]
        if not (at + 2 < len(tokens) and tokens[at + 1][0] == "word" and tokens[at + 2][0] == "punct" and tokens[at + 2][1] in (";", "{")):
            self.blocked.append((line, "its name is not written out"))
            return at + 1
        start = at
        if start and tokens[start - 1][1] == "pub":
            start -= 1
        elif start and tokens[start - 1][0] == "punct" and tokens[start - 1][1] == ")" and match[start - 1] and tokens[match[start - 1] - 1][1] == "pub":
            start = match[start - 1] - 1
        attrs = []
        seek = start - 1
        while seek >= 1 and tokens[seek][0] == "punct" and tokens[seek][1] == "]" and match[seek] >= 1 and tokens[match[seek] - 1][0] == "punct" and tokens[match[seek] - 1][1] == "#":
            attrs.append(self.attribute(tree, match[seek] - 1, match[seek]))
            seek = match[seek] - 2
        attrs.reverse()
        item = {"name": tokens[at + 1][1], "line": line, "attrs": attrs, "opened": tokens[at + 2][1] == "{", "items": [], "inner": []}
        if blocked is None:
            items.append(item)
        else:
            self.blocked.append((line, f"it stands inside {blocked}"))
        if not item["opened"]:
            return at + 3
        close = match[at + 2]
        item["end"] = tokens[close][2]
        self.read(tree, at + 3, close, item["items"], item["inner"], blocked)
        return close + 1


class Package:
    """The `[package] exclude` list of the crate's manifest, as this tool reads and writes it.

    One entry a line between `exclude = [` and `]`. Cargo reads each entry
    as a gitignore pattern, and the last entry that names a file decides.
    This tool reads the forms below and stops on any other, so that what
    it says the package leaves out is what Cargo leaves out:
      - a whole path from the crate root: a file (`/src/a_tests.rs`), or a
        directory with a closing `/` (`/tests/`);
      - a name at any depth under a directory, `*` standing for any run of
        characters within the name: every file or directory of that name
        (`/src/**/*_tests.rs`), or with a closing `/` only a directory
        (`/src/**/tests/`);
      - `!` before a whole file path: the package holds that file although
        a name before it leaves it out.
    """

    FORMS = (
        "this tool reads a whole path from the crate root (a file, or a directory with a closing `/`), a name at any "
        "depth under a directory (`/src/**/*_tests.rs`, `/src/**/tests/`), and `!` before a whole file path"
    )

    def __init__(self, config):
        self.path = os.path.join(ROOT, config["package_manifest"])
        self.crate = os.path.dirname(self.path)
        self.name = os.path.relpath(self.path, ROOT)
        with open(self.path, encoding="utf-8") as handle:
            self.lines = handle.read().split("\n")
        package = tomllib.loads("\n".join(self.lines)).get("package") or {}
        if "include" in package:
            raise SystemExit(
                f"unit-test-parts: {self.name} sets `[package] include`: Cargo then does not read `exclude`, and this tool "
                "answers for `exclude` only"
            )
        declared = package.get("exclude")
        self.first = next((index for index, line in enumerate(self.lines) if line.rstrip() == "exclude = ["), None)
        self.last = None
        written = None
        if self.first is not None:
            self.last = next((index for index in range(self.first, len(self.lines)) if self.lines[index].rstrip() == "]"), None)
        if self.last is not None:
            rows = [re.fullmatch(r'    "([^"\\]*)",', line) for line in self.lines[self.first + 1:self.last]]
            written = [row.group(1) for row in rows] if all(rows) else None
        if not isinstance(declared, list) or written != declared:
            raise SystemExit(
                f"unit-test-parts: {self.name} `[package] exclude` is not a list this tool reads: `exclude = [`, then one "
                'quoted entry and a comma on each line (`    "/src/a_tests.rs",`), then `]`'
            )
        self.entries = declared
        self.rules = [self.rule(entry) for entry in declared]

    def rule(self, entry):
        """One entry in the form this tool reads it."""
        if entry != entry.strip():
            # Cargo drops white space at the end of an entry: read with it, a
            # name would match other files here than in the package Cargo makes.
            raise SystemExit(
                f"unit-test-parts: {self.name} `[package] exclude` holds {entry!r}: an entry begins and ends without white "
                "space. Cargo drops it at the end of an entry, so this tool would read another entry than Cargo does"
            )
        keep = entry.startswith("!")
        text = entry[1:] if keep else entry
        if re.fullmatch(r"(?:/[^/*?\[\]!{}]+)+/?", text) and not (keep and text.endswith("/")):
            return {"text": entry, "kind": "keep" if keep else "dir" if text.endswith("/") else "file", "path": text}
        named = None if keep else re.fullmatch(r"((?:/[^/*?\[\]!{}]+)+/)\*\*/([^/?\[\]!{}]+)(/?)", text)
        if named and "**" not in named.group(2):
            name = re.compile("".join("[^/]*" if char == "*" else re.escape(char) for char in named.group(2)))
            return {"text": entry, "kind": "name", "base": named.group(1), "name": name, "dirs": bool(named.group(3))}
        raise SystemExit(f"unit-test-parts: {self.name} `[package] exclude` holds {entry!r}: {self.FORMS}")

    @staticmethod
    def reach(rule, path):
        """How an entry leaves the file at this package path out: "file" by the file itself, "above" by a directory over it, or None."""
        if rule["kind"] == "file":
            return "file" if path == rule["path"] else None
        if rule["kind"] == "dir":
            return "above" if path.startswith(rule["path"]) else None
        if rule["kind"] == "name" and path.startswith(rule["base"]):
            *above, last = path[len(rule["base"]):].split("/")
            if any(rule["name"].fullmatch(segment) for segment in above):
                return "above"
            if not rule["dirs"] and rule["name"].fullmatch(last):
                return "file"
        return None

    def covers(self, path):
        """The entry by which the list leaves the file at this package path out, or None: the last entry that names the file decides."""
        found = None
        for rule in self.rules:
            if rule["kind"] == "keep":
                if rule["path"] == path:
                    found = None
            elif self.reach(rule, path):
                found = rule
        return found

    def write(self, entries):
        self.lines[self.first + 1:self.last] = [f'    "{entry}",' for entry in entries]
        with open(self.path, "w", encoding="utf-8") as handle:
            handle.write("\n".join(self.lines))


class Tree:
    def __init__(self, config):
        self.config = config
        self.src = os.path.join(ROOT, config["source"])
        self.split = config["split_feature"]
        self.prefix = config["part_feature_prefix"]
        self.parts = config["parts"]
        # The part attribute: a line of its own among a test module's
        # attributes; the test attribute stays as it is for every reader of
        # the source.
        self.gated = re.compile(
            r"^(\s*)#\[cfg\(any\(not\(feature = \"" + re.escape(self.split)
            + r"\"\), feature = \"" + re.escape(self.prefix) + r"(\d+)\"\)\)\]\s*$"
        )
        self.multi_gates = {
            self.gate_text("", part, lanes): part
            for part in range(1, self.parts + 1)
            for lanes in (("voice",), ("extension",), tuple(SELECTORS))
        }
        self.files = {}
        self.sources = {}
        for base, dirs, names in os.walk(self.src):
            dirs.sort()
            for name in sorted(names):
                if name.endswith(".rs"):
                    self.load(os.path.join(base, name))
        under_src = list(self.files)
        # What this tool cannot read. check, plan and apply stop on it: a
        # module read wrongly would be counted, and listed, wrongly.
        self.unread = []
        self.module_path = {}
        self.reached = set()
        self.loads = {}
        self.subtrees = {}
        self.found = []
        self.nested = []
        self.bin_loads = []
        self.walk(os.path.join(self.src, "lib.rs"), [], True, None, True)
        # The bin targets' files are no modules of the library: their test
        # modules are never gated and not counted (the first part's row runs
        # the bins' tests).
        for path in under_src:
            rel = self.rel(path).split(os.sep)
            if rel == ["main.rs"] or (rel[0] == "bin" and (len(rel) == 2 or (len(rel) == 3 and rel[2] == "main.rs"))):
                self.walk(path, [], True, None, False)
        for path in under_src:
            if path not in self.reached:
                self.unread.append(
                    f"{self.rel(path)} is a source file no `mod` of the library or of a bin target reaches: "
                    "a module declared where this tool does not read would compile uncounted"
                )
        self.words = {path: set(WORD.findall("\n".join(lines))) for path, lines in self.files.items()}
        self.settle()
        self.find_uses()
        self.selected = {lane: self.selected_modules(lane) for lane in SELECTORS}
        self.package = Package(config) if config.get("package_manifest") else None

    def rel(self, path):
        return os.path.relpath(path, self.src)

    def load(self, path):
        """Read a source file once; False when there is no such file."""
        if path not in self.files:
            if not os.path.isfile(path):
                return False
            with open(path, encoding="utf-8") as handle:
                self.files[path] = handle.read().split("\n")
            self.sources[path] = Source(self, path, self.files[path])
        return True

    def gate_text(self, indent, part, lanes=()):
        if lanes:
            return "\n".join([
                f'{indent}#[cfg(any(',
                f'{indent}    not(feature = "{self.split}"),',
                f'{indent}    feature = "{self.prefix}{part}",',
                ",\n".join(f'{indent}    feature = "unit-{lane}"' for lane in lanes),
                f'{indent}))]',
            ])
        return f'{indent}#[cfg(any(not(feature = "{self.split}"), feature = "{self.prefix}{part}"))]'

    def resolve(self, path, own_dir, inline, name, explicit):
        """The file of `mod NAME;` declared in `path` inside the inline modules `inline`.

        The compiler's rule: beside a file that owns its directory (the root,
        a mod.rs, a file loaded with `#[path]`), else in the directory named
        after the file; an inline module adds its name. `#[path]` is read
        from the file's directory, or inside inline modules from theirs.
        """
        base = os.path.dirname(path) if own_dir else path[:-3]
        if explicit is not None:
            wanted = [os.path.normpath(os.path.join(base, *inline, explicit) if inline else os.path.join(os.path.dirname(path), explicit))]
        else:
            wanted = [os.path.join(base, *inline, name + ".rs"), os.path.join(base, *inline, name, "mod.rs")]
        return next((candidate for candidate in wanted if self.load(candidate)), None)

    def walk(self, path, module, own_dir, holder, library):
        """Read the modules of file `path`, the module `module`, inside test module `holder`."""
        if path in self.reached:
            if library and path in self.module_path:
                self.unread.append(f"{self.rel(path)} is loaded by a second `mod`: its modules would have two paths, and the list names one")
            return
        self.reached.add(path)
        source = self.sources[path]
        if library:
            self.module_path[path] = module
            for line, why in source.blocked:
                self.unread.append(f"{self.rel(path)}:{line + 1} declares a module this tool does not read: {why}")
            self.inner_cfg(path, source.inner, holder)
        self.level(path, source.items, module, own_dir, [], holder, library)

    def inner_cfg(self, path, inner, holder):
        for attr in inner:
            if holder is None and ((attr["pred"] is not None and names_test(attr["pred"])) or "cfg" in attr["applies"] or "cfg_attr" in attr["applies"]):
                self.unread.append(
                    f"{self.rel(path)}:{attr['first'] + 1} is an inner cfg attribute: a test module is read by the "
                    "test attribute above its `mod` line"
                )

    def level(self, path, items, module, own_dir, inline, holder, library):
        """Read the `mod` items of one module of file `path`."""
        for item in items:
            where = f"{self.rel(path)}:{item['line'] + 1}"
            test = next((a for a in item["attrs"] if a["pred"] is not None and needs_test(a["pred"])), None)
            part = next((a for a in item["attrs"] if a["part"] is not None), None)
            explicit = next((a for a in item["attrs"] if a["name"] == "path"), None)
            here = holder
            if holder is not None:
                if part is not None:
                    self.nested.append({"path": path, "part_line": part["first"], "part_end": part["last"], "part": part["part"], "holder": holder})
            elif library:
                if any({"cfg", "cfg_attr", "path"} & set(a["applies"]) for a in item["attrs"]):
                    self.unread.append(f"{where} takes a cfg or a path from a `cfg_attr`: this tool reads `cfg` and `path` attributes written out")
                if test is None:
                    if part is not None:
                        raise SystemExit(
                            f"unit-test-parts: {self.rel(path)}:{part['first'] + 1} carries a part attribute on a module "
                            "that is no test module: the part attribute stands under the module's test attribute"
                        )
                    if item["opened"]:
                        self.inner_cfg(path, item["inner"], None)
                elif not test["alone"]:
                    self.unread.append(f"{self.rel(path)}:{test['first'] + 1} is a test attribute that shares a line with other code: write it on a line of its own")
            if holder is None and test is not None:
                here = {
                    "path": path, "name": item["name"], "scope": inline, "names": [*module, item["name"]], "library": library,
                    "gate_first": test["first"], "gate_line": test["last"], "part_line": part["first"] if part else None,
                    "part_end": part["last"] if part else None, "decl_line": item["line"], "part": part["part"] if part else None, "own": set(), "body": None,
                }
                if item["opened"]:
                    here["body"] = (item["line"], min(item["end"] + 2, len(self.files[path])))
                self.found.append(here)
            if item["opened"]:
                if explicit is not None and library:
                    self.unread.append(f"{where} is an inline module with a `#[path]`: this tool does not read the files it loads")
                self.level(path, item["items"], [*module, item["name"]], own_dir, [*inline, item["name"]], here, library)
                continue
            if explicit is not None and explicit["value"] is None:
                target = None
            else:
                target = self.resolve(path, own_dir, inline, item["name"], explicit["value"] if explicit else None)
            if target is None:
                if library:
                    self.unread.append(f"{where} `mod {item['name']};` resolves to no file this tool can read")
                continue
            self.loads.setdefault(path, []).append(target)
            if here is not None:
                here["own"].add(target)
            elif not library:
                # A bin target's own module, outside its test modules: a
                # build of the package reads this file.
                self.bin_loads.append((path, item["line"], target))
            self.walk(target, [*module, item["name"]], explicit is not None or os.path.basename(target) == "mod.rs", here, library)

    def under(self, path):
        """A file and every file its `mod` lines load, at any depth."""
        if path not in self.subtrees:
            seen = {path}
            self.subtrees[path] = seen
            for child in self.loads.get(path, ()):
                seen |= self.under(child)
        return self.subtrees[path]

    def settle(self):
        """Size and name what the walk found: the candidates, the support modules, the bins' gated modules."""
        self.candidates = []
        self.support = []
        self.not_library = []
        self.owner_of_file = {}
        self.inline = {}
        for candidate in self.found:
            own = set()
            for path in candidate["own"]:
                own |= self.under(path)
            candidate["own"] = own
            candidate["size"] = sum(len(self.files[p]) for p in own)
            candidate["tests"] = sum(len(self.sources[p].tests) for p in own)
            if candidate["body"]:
                first, end = candidate["body"]
                candidate["size"] += end - first
                candidate["tests"] += sum(1 for line in self.sources[candidate["path"]].tests if first <= line < end)
            candidate["module"] = "::".join(candidate["names"])
            candidate["key"] = f"{self.rel(candidate['path'])}:{'::'.join([*candidate['scope'], candidate['name']])}"
            if not candidate["library"]:
                if candidate["part"] is not None:
                    self.not_library.append(candidate)
                continue
            if candidate["tests"] == 0 and candidate["part"] is None:
                # Test support: no test of its own to run in a part. It stays
                # in every part, as code outside every test module does.
                self.support.append(candidate)
                continue
            self.candidates.append(candidate)
            for path in own:
                self.owner_of_file[path] = candidate
            if candidate["body"]:
                self.inline.setdefault(candidate["path"], []).append(candidate)

    def owner(self, path, index):
        if path in self.owner_of_file:
            return self.owner_of_file[path]
        for candidate in self.inline.get(path, []):
            if candidate["body"][0] <= index < candidate["body"][1]:
                return candidate
        return None

    def in_test_module(self, path, index):
        """Whether a line lies in a test module of any target, the support modules included."""
        return any(
            path in module["own"] or (module["body"] and module["path"] == path and module["body"][0] <= index < module["body"][1])
            for module in self.found
        )

    def package_path(self, path):
        """A file's path in the package (`/src/a.rs`), or None for a file outside the crate."""
        inside = os.path.relpath(path, self.package.crate)
        return None if inside.startswith("..") else "/" + inside.replace(os.sep, "/")

    def test_files(self):
        """The files only a test build reads, by their path in the package: every file a test module of the library loads."""
        return {
            self.package_path(path): module
            for module in [*self.candidates, *self.support]
            for path in sorted(module["own"])
            if self.package_path(path)
        }

    def build_files(self):
        """The Rust sources a build without tests reads, by their path in the package: what the library and the bin targets load outside every test module."""
        test_only = set()
        for module in self.found:
            test_only |= module["own"]
        return {self.package_path(path) for path in self.reached if path not in test_only and self.package_path(path)}

    def names_another(self, path, index, candidate):
        """Whether a bare `NAME::` on this line names another module than the candidate.

        A bare path starts in the scope it stands in: the file's own module,
        or the innermost inline module around the line. Where that scope
        declares a module NAME of its own, the name is that module's.
        """
        items = self.sources[path].items
        while True:
            around = next((item for item in items if item["opened"] and item["line"] <= index <= item["end"]), None)
            if around is None:
                break
            items = around["items"]
        declared = next((item for item in items if item["name"] == candidate["name"]), None)
        return declared is not None and not (path == candidate["path"] and declared["line"] == candidate["decl_line"])

    def bare_use(self, path, index, line, bare, candidate):
        """Whether a `NAME::` on this line that no path leads to is a use of the candidate.

        In the braces of a `use`, and on a later line of one, the name is not
        bare: it continues the path before it (`use super::{NAME::item};`),
        so it is read as a use, as every such name was before the own-scope
        rule. Elsewhere the scope decides.
        """
        source = self.sources[path]
        for found in bare.finditer(line):
            if index in source.use_more:
                return True
            if index in source.use_first and line.count("{", 0, found.start()) > line.count("}", 0, found.start()):
                return True
            if not self.names_another(path, index, candidate):
                return True
        return False

    def uses_of(self, candidate):
        """The sites outside the module's own lines that seem to name it."""
        name = candidate["name"]
        parent = candidate["path"]
        # The module that declares it: an inline module of the file, or the file's own.
        parent_name = candidate["scope"][-1] if candidate["scope"] else os.path.basename(parent[:-3] if os.path.basename(parent) not in ("mod.rs", "lib.rs", "main.rs") else os.path.dirname(parent))
        # Under the declaring module: a path that leads to the name, or the bare name.
        led = re.compile(r"(?:\bsuper::|\bself::|\bcrate::(?:\w+::)*)" + re.escape(name) + r"\b")
        bare = re.compile(r"(?<![:\w])" + re.escape(name) + r"::")
        if not candidate["scope"] and parent_name == os.path.basename(self.src):
            far = re.compile(r"\bcrate::" + re.escape(name) + r"\b")
            far_word = "crate"
        else:
            far = re.compile(r"\b" + re.escape(parent_name) + r"::" + re.escape(name) + r"\b")
            far_word = parent_name
        parent_files = self.under(parent)
        sites = []
        for path, lines in self.files.items():
            if path in candidate["own"] or name not in self.words[path]:
                continue
            near = path in parent_files
            if not near and far_word not in self.words[path]:
                continue
            for index, line in enumerate(lines):
                if path == parent:
                    if index == candidate["decl_line"]:
                        continue
                    if candidate["body"] and candidate["body"][0] <= index < candidate["body"][1]:
                        continue
                if line.lstrip().startswith("//"):
                    continue
                if near:
                    named = led.search(line) or self.bare_use(path, index, line, bare, candidate)
                else:
                    named = far.search(line)
                if named:
                    sites.append((path, index))
        return sites

    def find_uses(self):
        """users[P]: the candidates that name P; outside[P]: a site outside every candidate."""
        self.users = {id(c): set() for c in self.candidates}
        self.outside = {}
        self.by_id = {id(c): c for c in self.candidates}
        for candidate in self.candidates:
            for path, index in self.uses_of(candidate):
                user = self.owner(path, index)
                if user is None:
                    self.outside.setdefault(id(candidate), f"{self.rel(path)}:{index + 1}")
                elif user is not candidate:
                    self.users[id(candidate)].add(id(user))
        self.needs = {id(c): set() for c in self.candidates}
        for provider, its_users in self.users.items():
            for user in its_users:
                self.needs[user].add(provider)

    def selected_modules(self, lane):
        """Apply nextest's two substring filters to module paths and function names.

        Include dependencies recursively, even if they have no matching tests.
        A generated name may not occur literally. A new exclusion must still
        pass the numbered inventory comparison before we use the fast lane.
        """
        selected = {id(c) for c in self.candidates if name_matches(lane, c["module"])}
        for path, source in self.sources.items():
            if not any(name_matches(lane, word) for word in self.words[path]):
                continue
            for index, token in enumerate(source.tokens):
                if index and source.tokens[index - 1][1] in ("fn", "mod") and name_matches(lane, token[1]):
                    candidate = self.owner(path, token[2])
                    if candidate:
                        selected.add(id(candidate))
        pending = list(selected)
        while pending:
            for needed in self.needs[pending.pop()] - selected:
                selected.add(needed)
                pending.append(needed)
        return selected


def gated_lanes(tree, candidate):
    if candidate["part_line"] is None:
        return ()
    gate = tree.files[candidate["path"]][candidate["part_line"]:candidate["part_end"] + 1]
    return tuple(lane for lane in SELECTORS if any(f'feature = "unit-{lane}"' in line for line in gate))


def required_lanes(tree, candidate):
    return tuple(lane for lane in SELECTORS if id(candidate) in tree.selected[lane])


def every_part_lines(tree, parts_of):
    """The lines every part compiles: the ungated test modules and the test support modules."""
    return sum(c["size"] for c in tree.candidates if parts_of[id(c)] is None) + sum(c["size"] for c in tree.support)


def violations(tree):
    """Why the tree's gates are inconsistent (see the module docstring)."""
    found = list(tree.unread)
    for candidate in tree.not_library:
        found.append(
            f"{candidate['key']} is gated to part {candidate['part']} but is not a module of the library "
            "(a bin target's tests run in the first part's row only): it must stay ungated"
        )
    for gate in tree.nested:
        found.append(
            f"{tree.rel(gate['path'])}:{gate['part_line'] + 1} gates a module inside another test module "
            f"({gate['holder']['key']}); only an outermost test module is gated"
        )
    for candidate in tree.candidates:
        part = candidate["part"]
        if part is not None:
            for lane in sorted(set(gated_lanes(tree, candidate)) ^ set(required_lanes(tree, candidate))):
                found.append(f"{candidate['key']} has the wrong unit-{lane} gate; run `scripts/unit-test-parts.py apply`")
        if part is not None and not 1 <= part <= tree.parts:
            found.append(f"{candidate['key']} is gated to part {part}; the list has {tree.parts} parts")
        if part is not None and id(candidate) in tree.outside:
            found.append(f"{candidate['key']} (part {part}) is named at {tree.outside[id(candidate)]}, outside every test module: it must stay ungated")
        for user_id in sorted(tree.users[id(candidate)], key=lambda i: tree.by_id[i]["key"]):
            user = tree.by_id[user_id]
            if part is not None and user["part"] != part:
                where = f"part {user['part']}" if user["part"] is not None else "every part"
                found.append(f"{user['key']} ({where}) names {candidate['key']} (part {part}): they must share a part, or {candidate['name']} must be ungated")
    ungated = every_part_lines(tree, {id(c): c["part"] for c in tree.candidates})
    if ungated > tree.config["ungated_lines_budget"]:
        found.append(
            f"the ungated test modules and the test support modules hold {ungated} lines, over the budget of "
            f"{tree.config['ungated_lines_budget']}: they compile in every part; run `scripts/unit-test-parts.py apply`"
        )
    found.extend(unread_feature_lines(tree))
    found.extend(package_problems(tree))
    return found


def stated_test_files(tree):
    """`packaged_test_files`: {package path: reason}, and what is wrong with the list."""
    stated = {}
    wrong = []
    for entry in tree.config.get("packaged_test_files") or []:
        path = entry.get("path") if isinstance(entry, dict) else None
        reason = entry.get("reason") if isinstance(entry, dict) else None
        if isinstance(path, str) and isinstance(reason, str) and reason.strip():
            stated[path] = reason
        else:
            wrong.append(f"`packaged_test_files` holds {json.dumps(entry)}: an entry names a `path` and the `reason` the package needs that file")
    return stated, wrong


def package_list(tree):
    """The `[package] exclude` list apply writes.

    What this tool does not write stays as written: a directory, a name, a
    file that is no Rust source of the crate. Then every test module file
    those do not cover, sorted, but the ones a stated reason keeps in the
    package. Last the `!` entries: a stated test module file that a name
    matches, and a listed file that is no test module file.
    """
    package = tree.package
    stated, _wrong = stated_test_files(tree)
    tests = tree.test_files()
    kept = [
        rule for rule in package.rules
        if rule["kind"] in ("dir", "name")
        or (rule["kind"] == "file" and os.path.exists(os.path.join(package.crate, rule["path"][1:])) and os.path.join(package.crate, rule["path"][1:]) not in tree.files)
    ]

    def by_name(path):
        # A name leaves the file itself out, and no directory over it is left out.
        reached = [package.reach(rule, path) for rule in kept]
        return "above" not in reached and any(rule["kind"] == "name" and how == "file" for rule, how in zip(kept, reached))

    files = sorted(path for path in tests if path not in stated and not any(package.reach(rule, path) for rule in kept))
    keeps = {path for path in stated if path in tests and by_name(path)}
    for rule in package.rules:
        path = rule["path"] if rule["kind"] == "keep" else None
        if path and path not in tests and os.path.isfile(os.path.join(package.crate, path[1:])) and by_name(path):
            keeps.add(path)
    return [*(rule["text"] for rule in kept), *files, *(f"!{path}" for path in sorted(keeps))]


def package_problems(tree):
    """Why the package would hold a test module file, or leave out a file a build of it reads.

    A test module's files are read by a test build only: the compiler does
    not look for the file of a `mod` its cfg leaves out, whatever the test
    attribute says beside `test`. So the package leaves every one of them
    out, and nothing a build without tests reads may be among what the list
    leaves out, by a line or by a name.
    """
    if tree.package is None:
        return []
    package = tree.package
    stated, found = stated_test_files(tree)
    tests = tree.test_files()
    for path, module in tests.items():
        by = package.covers(path)
        if path in stated:
            if by:
                found.append(
                    f"{path} is in `packaged_test_files` and in {package.name} `[package] exclude` (`{by['text']}`): the package "
                    "holds a file or leaves it out"
                )
        elif not by:
            found.append(
                f"{path} is a file of the test module {module['key']} and the package holds it: only a test build reads it. "
                f"Run `scripts/unit-test-parts.py apply`, which adds it to {package.name} `[package] exclude`, or state in "
                "`packaged_test_files` why the package needs it"
            )
    for path in stated:
        if path not in tests:
            found.append(f"`packaged_test_files` names {path}, which is no file of a test module")
    for index, rule in enumerate(package.rules):
        if rule["kind"] not in ("file", "keep"):
            continue
        entry, path = rule["text"], rule["path"]
        absolute = os.path.join(package.crate, path[1:])
        if rule["kind"] == "file":
            if path in tests:
                continue
            if os.path.isdir(absolute):
                found.append(f"{package.name} `[package] exclude` names {entry}, a directory: write it with a closing `/`")
            elif not os.path.exists(absolute):
                found.append(f"{package.name} `[package] exclude` names {entry}, which does not exist")
            elif absolute in tree.files:
                found.append(f"{package.name} `[package] exclude` names {entry}, which is no file of a test module: a build of the package would not find it")
            continue
        # A `!` entry: the package holds a file whose name an entry before it leaves out.
        over = next((other for other in package.rules if other["kind"] != "keep" and package.reach(other, path) == "above"), None)
        if not os.path.isfile(absolute):
            found.append(f"{package.name} `[package] exclude` names {entry}, which is no file")
        elif over:
            found.append(
                f"{package.name} `[package] exclude` names {entry} under a directory it leaves out (`{over['text']}`): this tool "
                "reads `!` only for a file that a name leaves out"
            )
        elif not any(other["kind"] == "name" and package.reach(other, path) == "file" for other in package.rules[:index]):
            found.append(f"{package.name} `[package] exclude` names {entry}, which no name before it leaves out")
    # What a build without tests reads must stay in the package.
    for path in sorted(tree.build_files()):
        by = package.covers(path)
        if by is None or by["kind"] == "file":
            continue  # a whole path is refused above
        if package.reach(by, path) == "above":
            found.append(
                f"{path} is no file of a test module and {package.name} `[package] exclude` leaves its directory out (`{by['text']}`): "
                "a build of the package would not find it. Move it out of that directory"
            )
        else:
            found.append(
                f"{path} is no file of a test module and {package.name} `[package] exclude` leaves it out (`{by['text']}`): "
                f"a build of the package would not find it. Rename it, or list it in that exclude as `!{path}` after `{by['text']}`"
            )
    left_out = {os.path.join(package.crate, path[1:]): path for path in tests if path not in stated}
    for path in sorted(tree.sources):
        for line, written in tree.sources[path].includes:
            if tree.in_test_module(path, line):
                continue
            target = os.path.normpath(os.path.join(os.path.dirname(path), written))
            inside = tree.package_path(target)
            by = package.covers(inside) if inside else None
            if target in left_out:
                found.append(
                    f"{tree.rel(path)}:{line + 1} includes {left_out[target]}, a test module file, from code outside every test "
                    "module: a build of the package would not find it. Include it from a test module, or state the file in `packaged_test_files`"
                )
            elif by:
                found.append(
                    f"{tree.rel(path)}:{line + 1} includes {inside}, which {package.name} `[package] exclude` leaves out (`{by['text']}`), "
                    "from code outside every test module: a build of the package would not find it"
                )
        for line in tree.sources[path].unread_includes:
            if not tree.in_test_module(path, line):
                found.append(
                    f"{tree.rel(path)}:{line + 1} includes a path that is not one string written out, from code outside every "
                    "test module: this tool cannot tell whether the package holds that file. Write the path as one string"
                )
    for path, line, target in tree.bin_loads:
        if target in left_out:
            found.append(
                f"{tree.rel(path)}:{line + 1} loads {left_out[target]}, a test module file of the library, as a module of a bin "
                "target: a build of the package would not find it"
            )
    return found


def unread_feature_lines(tree):
    """Source lines that name a split feature where this tool does not read one.

    The tool knows a gated module by its part attribute, and only the modules
    it knows are in the list and so in a later part's filter. A part attribute
    it cannot attach to an outermost test module of the library (it shares
    its line with other code, it is on another kind of item, or the module is
    one this tool does not read) would compile that code in one part and
    select its tests in none after the first. So every line outside a comment
    that names the split feature or a part feature must be the part attribute
    of a module the tool read, or a line of the crate root's lint attribute,
    which is compared whole.
    """
    names = re.compile(r'"(?:' + re.escape(tree.split) + "|" + re.escape(tree.prefix) + r'\d+|unit-voice|unit-extension)"')
    read = {
        (c["path"], line) for c in [*tree.candidates, *tree.not_library, *tree.nested]
        if c["part_line"] is not None for line in range(c["part_line"], c["part_end"] + 1)
    }
    root = os.path.join(tree.src, "lib.rs")
    lint = (
        '#![cfg_attr(all(feature="' + tree.split + '",not(all('
        + ",".join(f'feature="{tree.prefix}{part}"' for part in range(1, tree.parts + 1))
        + "))),allow(unused_imports,dead_code,clippy::items_after_test_module))]"
    )
    lint_lines = set()
    lines = tree.files.get(root, [])
    for index, line in enumerate(lines):
        if line.strip() != "#![cfg_attr(":
            continue
        end = index
        while end < len(lines) and lines[end].strip() != ")]":
            end += 1
        if end < len(lines) and "".join("".join(lines[index:end + 1]).split()).replace(",)", ")") == lint:
            lint_lines.update(range(index, end + 1))
    found = []
    for path in sorted(tree.files):
        for index, line in enumerate(tree.files[path]):
            if line.lstrip().startswith("//") or not names.search(line):
                continue
            if (path, index) in read or (path == root and index in lint_lines):
                continue
            found.append(
                f"{tree.rel(path)}:{index + 1} names a unit split feature where this tool reads none: a part attribute is a "
                "line of its own among the attributes of an outermost test module of the library; anything else would compile "
                "in one part and run in no later part's row"
            )
    return found


def assign(tree, rebalance):
    """Each candidate's part after apply (None: ungated). Returns ({id: part}, {id: why it stays ungated}).

    One pass reads the parts as they stand. A pass that moves a module
    changes which parts name another module, so the passes repeat on their
    own result until it rests: apply then rests after one run.
    """
    decided, pinned = assign_pass(tree, rebalance, {id(c): c["part"] for c in tree.candidates})
    for _ in range(len(tree.candidates) + 1):
        again, pinned = assign_pass(tree, False, decided)
        if again == decided:
            break
        decided = again
    return decided, pinned


def assign_pass(tree, rebalance, parts):
    """One pass of the assignment over the parts given (None: ungated)."""
    share = tree.config["shared_min_users"]
    current = {id(c): (None if rebalance else parts[id(c)]) for c in tree.candidates}
    current = {key: (part if part is None or 1 <= part <= tree.parts else None) for key, part in current.items()}
    pinned = dict(tree.outside)
    over_budget = every_part_lines(tree, current) > tree.config["ungated_lines_budget"]
    for candidate in tree.candidates:
        count = len(tree.users[id(candidate)])
        if count >= share and current[id(candidate)] is None:
            pinned.setdefault(id(candidate), f"shared by {count} test modules")
    # An ungated module that modules of more than one part name stays where
    # it is: to gate it, every module that names it would have to move into
    # one part, and the modules those name with them.
    for candidate in tree.candidates:
        if id(candidate) in pinned or current[id(candidate)] is not None:
            continue
        named_from = sorted({current[user] for user in tree.users[id(candidate)] if user not in pinned and current[user] is not None})
        if len(named_from) > 1:
            pinned[id(candidate)] = f"named by modules of parts {' and '.join(str(part) for part in named_from)}"
    queue = list(pinned)
    while queue:
        item = queue.pop()
        for provider in tree.needs[item]:
            if provider not in pinned:
                pinned[provider] = f"named by ungated {tree.by_id[item]['key']}"
                queue.append(provider)
    for item in pinned:
        current[item] = None
    parent = {}

    def find(x):
        while parent.setdefault(x, x) != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x

    free = [c for c in tree.candidates if id(c) not in pinned]
    for candidate in free:
        find(id(candidate))
        for user in tree.users[id(candidate)]:
            if user not in pinned:
                parent[find(id(candidate))] = find(user)
    groups = {}
    for candidate in free:
        groups.setdefault(find(id(candidate)), []).append(candidate)
    weight = [0] * (tree.parts + 1)
    decided = {}
    pending = []
    for group in groups.values():
        held = {}
        for candidate in group:
            if current[id(candidate)] is not None:
                held[current[id(candidate)]] = held.get(current[id(candidate)], 0) + candidate["size"]
        if held:
            # Sticky: the part that already holds most of the group's lines.
            part = max(sorted(held), key=lambda p: held[p])
            for candidate in group:
                decided[id(candidate)] = part
            weight[part] += sum(c["size"] for c in group)
        elif rebalance or over_budget or not tree.config.get("leave_new_modules_ungated", True):
            pending.append(group)
        else:
            for candidate in group:
                decided[id(candidate)] = None
    for group in sorted(pending, key=lambda g: (-sum(c["size"] for c in g), min(c["key"] for c in g))):
        part = min(range(1, tree.parts + 1), key=lambda p: (weight[p], p))
        for candidate in group:
            decided[id(candidate)] = part
        weight[part] += sum(c["size"] for c in group)
    for item in pinned:
        decided[item] = None
    return decided, pinned


def modules_by_part(tree, parts_of):
    listed = {str(part): [] for part in range(1, tree.parts + 1)}
    for candidate in tree.candidates:
        part = parts_of[id(candidate)]
        if part is not None:
            listed[str(part)].append(candidate["module"])
    return {part: sorted(names) for part, names in listed.items()}


def summary(tree, parts_of):
    total = sum(len(lines) for lines in tree.files.values())
    held = [*tree.candidates, *tree.support]
    lines = [f"crate lines: {total}; test modules: {len(held)}, {sum(c['size'] for c in held)} lines, {sum(c['tests'] for c in held)} tests"]
    gated = sum(c["size"] for c in tree.candidates if parts_of[id(c)] is not None)
    for part in range(1, tree.parts + 1):
        mine = [c for c in tree.candidates if parts_of[id(c)] == part]
        size = sum(c["size"] for c in mine)
        lines.append(f"  part {part}: {len(mine)} modules, {size} lines, {sum(c['tests'] for c in mine)} tests; its build leaves out {gated - size} lines ({(gated - size) / total:.1%} of the crate)")
    ungated = [c for c in tree.candidates if parts_of[id(c)] is None]
    lines.append(
        f"  every part: {len(ungated)} modules, {sum(c['size'] for c in ungated)} lines, {sum(c['tests'] for c in ungated)} tests, and "
        f"{len(tree.support)} support modules without tests, {sum(c['size'] for c in tree.support)} lines: "
        f"{every_part_lines(tree, parts_of)} lines (budget {tree.config['ungated_lines_budget']} lines)"
    )
    if tree.package is not None:
        tests = tree.test_files()
        stated, _wrong = stated_test_files(tree)
        left_out = sum(1 for path in tests if tree.package.covers(path))
        lines.append(
            f"  package: {len(tests)} test module files, {left_out} left out by `[package] exclude`, "
            f"{sum(1 for path in tests if path in stated)} held by a stated reason"
        )
    return lines


def exclusions(tree, lane):
    """Invalidate the shortcut on a change to an omitted module or local macro.

    A macro can manufacture a name the source scan never saw. Refresh the
    inventory from all numbered binaries, never from the smaller binary.
    """
    digest = hashlib.sha256()

    def add(*values):
        digest.update(json.dumps(values).encode() + b"\n")

    add(SELECTORS[lane])
    for candidate in sorted(tree.candidates, key=lambda c: c["module"]):
        if candidate["part"] is None or id(candidate) in tree.selected[lane]:
            continue
        path = candidate["path"]
        end = candidate["body"][1] if candidate["body"] else candidate["decl_line"] + 1
        add(candidate["module"], tree.rel(path), tree.files[path][candidate["gate_first"]:end])
        for child in sorted(candidate["own"]):
            add(tree.rel(child), tree.files[child])
    for path in sorted(tree.files):
        if "macro_rules" in tree.words[path]:
            add(tree.rel(path), tree.files[path])
    return digest.hexdigest()


# This probe makes billed calls and is intentionally outside the CI suite.
# A default nextest listing marks ignored cases as mismatches, even when
# their names fit the filter. Check them before collecting runnable cases.
LIVE_VOICE_PROBE = "console_voice::summary::tests::console_voice_summary_live_latency_and_context_retention"


def selection(path, lane):
    with open(path, encoding="utf-8") as handle:
        suites = json.load(handle)["rust-suites"]
    if set(suites) != {"meerkat-meta"} or suites["meerkat-meta"]["status"] != "listed":
        raise ValueError(f"{path} must list just the meerkat-meta library")
    cases = suites["meerkat-meta"]["testcases"]
    for name, case in cases.items():
        if not name_matches(lane, name):
            continue
        if lane == "voice" and name == LIVE_VOICE_PROBE:
            if case.get("ignored") is not True or case["filter-match"]["status"] != "mismatch":
                raise ValueError(f"{path}: the billed voice probe must remain ignored")
        elif case.get("ignored") is not False or case["filter-match"].get("reason") == "ignored":
            raise ValueError(f"{path}: {name} is ignored or lacks a valid ignored flag")
    matches = [name for name, case in cases.items() if case["filter-match"]["status"] == "matches"]
    if not matches or not all(name_matches(lane, name) for name in matches):
        raise ValueError(f"{path} must select only {lane} cases, at least one")
    return matches


def inventory_for(lane):
    with open(os.path.join(ROOT, "scripts", f"unit-{lane}-tests.json"), encoding="utf-8") as handle:
        inventory = json.load(handle)
    tests = inventory["matches"]
    if not tests or tests != sorted(set(tests)) or not all(name_matches(lane, name) for name in tests):
        raise ValueError(f"expected a sorted, unique, nonempty {lane} inventory")
    return inventory


def verify_selection(path, lane, part=None):
    expected = inventory_for(lane)["matches"]
    if part is not None:
        # Verify fresh numbered results against the proposed inventory. A
        # stale listing used to refresh an exclusion digest must never hide
        # a newly generated case. Shared modules run only in the first part.
        with open(LIST, encoding="utf-8") as handle:
            config = json.load(handle)
        if part not in {str(i) for i in range(1, config["parts"] + 1)}:
            raise ValueError(f"invalid unit part {part}")
        owners = {module: number for number, modules in config["modules"].items() for module in modules}

        def owner(name):
            return next((number for module, number in owners.items() if name.startswith(module + "::")), "1")

        expected = [name for name in expected if owner(name) == part]
    actual = sorted(selection(path, lane))
    if actual != expected:
        missing = sorted(set(expected) - set(actual))
        extra = sorted(set(actual) - set(expected))
        raise ValueError(f"{lane} inventory mismatch: missing {missing}, extra {extra}")
    print(f"unit-test-parts: verified {len(actual)} {lane} cases")
    return 0


def numbered_inventory(tree, paths, lane):
    if len(paths) != tree.parts:
        raise ValueError("supply a filtered nextest JSON list from each numbered part, in order")
    names = []
    for part, path in enumerate(paths, 1):
        for name in selection(path, lane):
            owner = next((c for c in tree.candidates if name.startswith(c["module"] + "::")), None)
            if ((owner and owner["part"]) or 1) != part:
                raise ValueError(f"{name} does not belong to part {part}")
            if owner and owner["part"] and id(owner) not in tree.selected[lane]:
                raise ValueError(f"{lane} harness omits {name} from part {part}")
            names.append(name)
    if len(names) != len(set(names)):
        raise ValueError(f"numbered parts selected duplicate {lane} tests")
    return {"excluded_sha256": exclusions(tree, lane), "matches": sorted(names)}


def part_filter(config, part):
    if part == 1:
        return ""
    modules = config["modules"].get(str(part))
    if not modules:
        raise ValueError(f"the list holds no module for part {part}")
    return f"test(/^({'|'.join(modules)})::/)"


def refresh_inventory(tree, lane):
    """Only publish after fresh numbered and dedicated binaries agree."""
    features = {"voice": "openai-live", "extension": "extension-state,announcement-test-faults,console-test-faults"}
    cases = " | ".join(f"test({name})" for name in SELECTORS[lane])
    scripts = os.path.join(ROOT, "scripts")
    target = os.path.join(scripts, f"unit-{lane}-tests.json")
    with tempfile.TemporaryDirectory(dir=scripts) as tmp:
        def listing(feature, own=""):
            path = os.path.join(tmp, feature + ".json")
            with open(path, "w", encoding="utf-8") as handle:
                subprocess.run([
                    os.path.join(scripts, "repo-cargo"), "nextest", "list", "--locked", "-p", "meerkat-meta",
                    "--lib", "--features", f"{features[lane]},unit-split,{feature}",
                    "-E", f"({cases}) & ({own})" if own else cases, "--message-format", "json",
                ], cwd=ROOT, stdout=handle, check=True)
            return path

        paths = [listing(f"unit-part-{n}", part_filter(tree.config, n)) for n in range(1, tree.parts + 1)]
        proposed = numbered_inventory(tree, paths, lane)
        selected = sorted(selection(listing(f"unit-{lane}"), lane))
        if selected != proposed["matches"]:
            raise ValueError(f"{lane} dedicated selection differs from the numbered union")
        with open(LIST, encoding="utf-8") as handle:
            current = Tree(json.load(handle))
        if current.config != tree.config or current.files != tree.files:
            raise ValueError("source or ownership changed during refresh")
        path = os.path.join(tmp, "inventory.json")
        with open(path, "w", encoding="utf-8") as handle:
            print(json.dumps(proposed, indent=2), file=handle)
        os.replace(path, target)
        print(f"unit-test-parts: refreshed {len(selected)} {lane} cases")
    return 0


def main(argv):
    if len(argv) > 1 and argv[1].startswith(("voice-", "extension-")):
        try:
            return run(argv)
        except (KeyError, OSError, TypeError, ValueError, subprocess.CalledProcessError) as error:
            sys.stderr.write(f"unit-test-parts: {error}\n")
            return 1
    return run(argv)


def run(argv):
    lane = argv[1].split("-")[0] if len(argv) > 1 else None
    if len(argv) in (3, 4) and lane in SELECTORS and argv[1] == f"{lane}-verify":
        return verify_selection(argv[2], lane, argv[3] if len(argv) == 4 else None)
    if len(argv) == 3 and argv[1] == "filter":
        # The nextest filter of a part's row, from the list alone (no scan):
        # nothing for the first part, the part's own modules for the others.
        with open(LIST, encoding="utf-8") as handle:
            config = json.load(handle)
        if not argv[2].isdigit() or not 1 <= int(argv[2]) <= config["parts"]:
            sys.stderr.write(f"unit-test-parts: part must be 1 to {config['parts']}\n")
            return 2
        try:
            own = part_filter(config, int(argv[2]))
        except ValueError as error:
            sys.stderr.write(f"unit-test-parts: {error}\n")
            return 1
        if own:
            print(own)
        return 0
    inspect = {f"{feature}-{mode}" for feature in SELECTORS for mode in ("eligible", "inventory", "refresh")}
    if len(argv) < 2 or argv[1] not in {"check", "apply", "plan"} | inspect:
        sys.stderr.write("usage: unit-test-parts.py check | apply [--rebalance] | plan [--rebalance] [--list] | filter PART | {voice,extension}-eligible | {voice,extension}-inventory LIST... | {voice,extension}-refresh | {voice,extension}-verify LIST [PART]\n")
        return 2
    mode = argv[1]
    with open(LIST, encoding="utf-8") as handle:
        config = json.load(handle)
    tree = Tree(config)
    if mode == "check" or mode in inspect:
        found = violations(tree)
        now = {id(c): c["part"] for c in tree.candidates}
        if modules_by_part(tree, now) != config["modules"]:
            found.append(f"{os.path.relpath(LIST, ROOT)} `modules` is not the tree's gated modules by part; run `scripts/unit-test-parts.py apply`")
        if mode == f"{lane}-eligible" and not found and inventory_for(lane)["excluded_sha256"] != exclusions(tree, lane):
            found.append(f"{lane} exclusions changed; use the numbered parts until their inventory is refreshed")
        if mode == f"{lane}-inventory" and not found:
            # Archived lists can corroborate a recorded inventory, but
            # cannot establish a new exclusion digest for changed source.
            archived = numbered_inventory(tree, argv[2:], lane)
            if archived != inventory_for(lane):
                raise ValueError(f"archived lists cannot certify a new inventory; run {lane}-refresh")
            print(json.dumps(archived, indent=2))
            return 0
        if mode == f"{lane}-refresh" and not found:
            if len(argv) != 2:
                raise ValueError("refresh takes no archived lists")
            return refresh_inventory(tree, lane)
        for line in summary(tree, now):
            print(line, file=sys.stderr if mode == f"{lane}-inventory" else sys.stdout)
        for item in found:
            sys.stderr.write(f"unit-test-parts: {item}\n")
        print("unit-test-parts: " + ("ok" if not found else f"{len(found)} problem(s)"), file=sys.stderr if mode == f"{lane}-inventory" else sys.stdout)
        return 1 if found else 0
    if tree.unread:
        # Nothing is assigned or written over source this tool cannot read.
        for item in tree.unread:
            sys.stderr.write(f"unit-test-parts: {item}\n")
        print(f"unit-test-parts: {len(tree.unread)} problem(s); nothing written")
        return 1
    rebalance = "--rebalance" in argv
    parts_of, pinned = assign(tree, rebalance)
    for line in summary(tree, parts_of):
        print(line)
    if "--list" in argv:
        for candidate in sorted(tree.candidates, key=lambda c: -c["size"]):
            part = parts_of[id(candidate)]
            why = f"  ({pinned[id(candidate)]})" if id(candidate) in pinned else ""
            print(f"  {'part ' + str(part) if part else 'every  '}  {candidate['size']:7d}  {candidate['tests']:4d} tests  {candidate['module']}{why}")
        for candidate in sorted(tree.support, key=lambda c: -c["size"]):
            print(f"  every    {candidate['size']:7d}     0 tests  {candidate['module']}  (test support: no test of its own)")
    # The edits, per file: a part attribute written under the module's test
    # attribute, rewritten in place, or removed. Applied from the last line
    # up, so an inserted or removed line moves no line still to edit.
    edits = {}
    for gate in [*tree.not_library, *tree.nested]:
        edits.setdefault(gate["path"], []).append((gate["part_line"], gate["part_end"] + 1, []))
    for candidate in tree.candidates:
        part = parts_of[id(candidate)]
        lanes = required_lanes(tree, candidate) if part is not None else ()
        if part == candidate["part"] and gated_lanes(tree, candidate) == lanes:
            continue
        indent = re.match(r"^(\s*)", tree.files[candidate["path"]][candidate["gate_first"]]).group(1)
        replacement = tree.gate_text(indent, part, lanes).splitlines() if part is not None else []
        if candidate["part_line"] is None:
            start = end = candidate["gate_line"] + 1
        else:
            start, end = candidate["part_line"], candidate["part_end"] + 1
        edits.setdefault(candidate["path"], []).append((start, end, replacement))
    changed = sum(len(items) for items in edits.values())
    touched = set(edits)
    if mode == "apply":
        for path, items in edits.items():
            lines = tree.files[path]
            for start, end, replacement in sorted(items, reverse=True):
                lines[start:end] = replacement
    listed = modules_by_part(tree, parts_of)
    list_changed = listed != config["modules"]
    # The package's exclude list: every test module file, as the list stands
    # in the manifest (the gates move no file).
    excluded = package_list(tree) if tree.package is not None else None
    exclude_changed = tree.package is not None and excluded != tree.package.entries
    if mode == "apply":
        for path in touched:
            with open(path, "w", encoding="utf-8") as handle:
                handle.write("\n".join(tree.files[path]))
        if list_changed:
            config["modules"] = listed
            with open(LIST, "w", encoding="utf-8") as handle:
                json.dump(config, handle, indent=2)
                handle.write("\n")
        if exclude_changed:
            tree.package.write(excluded)
        said = f"unit-test-parts: rewrote {changed} gate line(s) in {len(touched)} file(s); list {'rewritten' if list_changed else 'unchanged'}"
        if tree.package is not None:
            said += f"; package exclude {'rewritten' if exclude_changed else 'unchanged'}"
        if exclude_changed:
            # The Bazel module lock records every workspace manifest by its
            # digest: a push with the rewritten manifest and the old lock is
            # refused.
            said += "\nunit-test-parts: the manifest changed: run `make buildbuddy-lock-update` and commit MODULE.bazel.lock with it"
    else:
        said = f"unit-test-parts: apply would rewrite {changed} gate line(s); list {'would change' if list_changed else 'unchanged'}"
        if tree.package is not None:
            said += f"; package exclude {'would change' if exclude_changed else 'unchanged'}"
    print(said)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
