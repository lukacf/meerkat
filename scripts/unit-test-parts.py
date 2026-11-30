#!/usr/bin/env python3
"""The parts of a crate's unit-test build (ci/meerkat-meta-unit-parts.json).

A crate's library test binary is one rustc of the whole crate with every unit
test, and that compile's memory grows with the crate. For a crate whose lib
test no longer fits a hosted runner with margin, the CI planner
(scripts/ci-cargo-lanes.mjs, UNIT_SPLIT_PACKAGES) runs the unit rows in parts:
a part row builds with `<split feature>,<part feature>N` and compiles the
unit-test modules of part N plus the test code every part needs.

A unit-test module of part N is declared, at the top level of its parent
file, with a part attribute under its `#[cfg(test)]`:

    #[cfg(test)]
    #[cfg(any(not(feature = "unit-split"), feature = "unit-part-N"))]
    mod my_tests;

so a build without the split feature and a build with every feature compile
every test, and the line `#[cfg(test)]` stays what every reader of the
source knows a test module by. A module with no part attribute is in every
part.

    unit-test-parts.py check     the tree is consistent and matches the list
    unit-test-parts.py apply     assign what is unassigned, write gates + list
    unit-test-parts.py apply --rebalance
                                 forget the current parts and assign afresh
    unit-test-parts.py plan      print what apply would do, change nothing
    unit-test-parts.py filter N  print the nextest filter of part N's row
                                 (nothing for the first part), from the list

Rules (check fails on each; apply restores them):
  - a module that names a gated module (`super::NAME`, `NAME::item`, ...) is
    gated to the same part: a part's build leaves the other parts' modules
    out, so a use from another part or from ungated code would not compile;
  - a test module named from code outside every test module, and whatever it
    names, stays ungated; so does a module named by `shared_min_users` or
    more other test modules (shared test support), so its users need not
    share one part;
  - the ungated test modules stay under `ungated_lines_budget` lines: they
    compile in every part. A new test module may stay ungated while it fits;
    past the budget, `apply` assigns the unassigned ones to the lightest part;
  - the list's `modules` are exactly the gated modules by part. The planner
    runs a part after the first with a filter on its own modules (the first
    part runs everything it compiles), so each test runs in one part;
  - a line outside a comment that names the split feature or a part feature
    is the part attribute of a module read as above (one line directly under
    the `#[cfg(test)]` of a top-level `mod`, only one-line attributes down to
    the `mod` line) or a line of the crate root's lint attribute: a part
    attribute this tool cannot attach to a module would compile in one part
    and be in no later part's filter.

Assignment is sticky: a gated module keeps its part while that is
consistent; an unassigned group goes to the lightest part.
References are found by name, without expanding macros: a use this misses is
a compile error of a part build, and a name matched by accident only keeps
two modules together.
"""
import json
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LIST = os.path.join(ROOT, "ci", "meerkat-meta-unit-parts.json")

ATTR = re.compile(r"^\s*#\[.*\]\s*$")
PATH_ATTR = re.compile(r'^\s*#\[path\s*=\s*"([^"]+)"\]')
MOD_DECL = re.compile(r"^\s*(?:pub(?:\([a-z:]+\))?\s+)?mod\s+([A-Za-z0-9_]+)\s*;")
MOD_OPEN = re.compile(r"^\s*(?:pub(?:\([a-z:]+\))?\s+)?mod\s+([A-Za-z0-9_]+)\s*\{")
TEST_ATTR = re.compile(r"^\s*#\[(?:tokio::)?test(?:\(.*\))?\]\s*$")
PLAIN = re.compile(r"^(\s*)#\[cfg\(test\)\]\s*$")
WORD = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")


def depths(lines):
    """Brace depth at the start of each line, skipping comments and literals."""
    text = "\n".join(lines)
    out = [0]
    depth = 0
    i = 0
    n = len(text)
    block = 0
    while i < n:
        c = text[i]
        if c == "\n":
            out.append(depth)
            i += 1
        elif block:
            if text.startswith("*/", i):
                block -= 1
                i += 2
            elif text.startswith("/*", i):
                block += 1
                i += 2
            else:
                i += 1
        elif text.startswith("//", i):
            j = text.find("\n", i)
            i = n if j < 0 else j
        elif text.startswith("/*", i):
            block = 1
            i += 2
        elif c == '"':
            i += 1
            while i < n and text[i] != '"':
                if text[i] == "\\":
                    i += 1
                    if i < n and text[i] == "\n":
                        out.append(depth)
                elif text[i] == "\n":
                    out.append(depth)
                i += 1
            i += 1
        elif c in "rb" and re.match(r'(?:br|rb|r)(#*)"', text[i:i + 12]) and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            m = re.match(r'(?:br|rb|r)(#*)"', text[i:i + 12])
            close = '"' + m.group(1)
            j = text.find(close, i + m.end())
            j = n if j < 0 else j
            for _ in range(text.count("\n", i, j)):
                out.append(depth)
            i = j + len(close)
        elif c == "'":
            m = re.match(r"'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^\\'\n])'", text[i:i + 14])
            i += m.end() if m else 1
        elif c == "{":
            depth += 1
            i += 1
        elif c == "}":
            depth -= 1
            i += 1
        else:
            i += 1
    return out


class Tree:
    def __init__(self, config):
        self.config = config
        self.src = os.path.join(ROOT, config["source"])
        self.split = config["split_feature"]
        self.prefix = config["part_feature_prefix"]
        self.parts = config["parts"]
        # The part attribute: a line of its own under the module's
        # `#[cfg(test)]`, which stays as it is for every reader of the source.
        self.gated = re.compile(
            r"^(\s*)#\[cfg\(any\(not\(feature = \"" + re.escape(self.split)
            + r"\"\), feature = \"" + re.escape(self.prefix) + r"(\d+)\"\)\)\]\s*$"
        )
        self.files = {}
        for base, _dirs, names in os.walk(self.src):
            for name in sorted(names):
                if name.endswith(".rs"):
                    path = os.path.join(base, name)
                    with open(path, encoding="utf-8") as handle:
                        self.files[path] = handle.read().split("\n")
        self.words = {path: set(WORD.findall("\n".join(lines))) for path, lines in self.files.items()}
        self.depth = {}
        for path, lines in self.files.items():
            self.depth[path] = depths(lines)
            if len(self.depth[path]) != len(lines):
                raise SystemExit(f"unit-test-parts: lost the line count of {self.rel(path)}")
        self.subtrees = {}
        self.module_path = {}
        self.walk(os.path.join(self.src, "lib.rs"), [])
        self.find_candidates()
        self.find_uses()

    def rel(self, path):
        return os.path.relpath(path, self.src)

    def gate_text(self, indent, part):
        return f'{indent}#[cfg(any(not(feature = "{self.split}"), feature = "{self.prefix}{part}"))]'

    @staticmethod
    def module_dir(path):
        base = os.path.basename(path)
        if base in ("mod.rs", "lib.rs", "main.rs"):
            return os.path.dirname(path)
        return path[:-3]

    def resolve(self, parent, name, explicit):
        if explicit:
            candidate = os.path.normpath(os.path.join(os.path.dirname(parent), explicit))
            return candidate if candidate in self.files else None
        directory = self.module_dir(parent)
        for candidate in (os.path.join(directory, name + ".rs"), os.path.join(directory, name, "mod.rs")):
            if candidate in self.files:
                return candidate
        return None

    def children(self, path):
        """(line index, name, child file) of each top-level `mod NAME;`."""
        found = []
        explicit = None
        for index, line in enumerate(self.files[path]):
            attr = PATH_ATTR.match(line)
            if attr:
                explicit = attr.group(1)
                continue
            decl = MOD_DECL.match(line)
            if decl and self.depth[path][index] == 0:
                child = self.resolve(path, decl.group(1), explicit)
                if child:
                    found.append((index, decl.group(1), child))
            if line.strip() and not ATTR.match(line):
                explicit = None
        return found

    def walk(self, path, module):
        """The module path of each file reached from lib.rs by top-level `mod NAME;`."""
        if path in self.module_path:
            return
        self.module_path[path] = module
        for _index, name, child in self.children(path):
            self.walk(child, [*module, name])

    def subtree(self, path):
        if path in self.subtrees:
            return self.subtrees[path]
        seen = {path}
        self.subtrees[path] = seen
        explicit = None
        for line in self.files[path]:
            attr = PATH_ATTR.match(line)
            if attr:
                explicit = attr.group(1)
                continue
            decl = MOD_DECL.match(line)
            if decl:
                child = self.resolve(path, decl.group(1), explicit)
                if child and child not in seen:
                    seen |= self.subtree(child)
            if line.strip() and not ATTR.match(line):
                explicit = None
        return seen

    def find_candidates(self):
        raw = []
        for path, lines in self.files.items():
            depth_at = self.depth[path]
            for index, line in enumerate(lines):
                if depth_at[index] != 0:
                    continue
                decl = MOD_DECL.match(line)
                opened = MOD_OPEN.match(line) if not decl else None
                if not decl and not opened:
                    continue
                top = index
                while top > 0 and ATTR.match(lines[top - 1]):
                    top -= 1
                gate_line = None
                part_line = None
                part = None
                explicit = None
                for at in range(top, index):
                    if PLAIN.match(lines[at]):
                        gate_line = at
                    gated = self.gated.match(lines[at])
                    if gated:
                        part_line = at
                        part = int(gated.group(2))
                    attr = PATH_ATTR.match(lines[at])
                    if attr:
                        explicit = attr.group(1)
                if gate_line is None:
                    if part_line is not None:
                        raise SystemExit(
                            f"unit-test-parts: {self.rel(path)}:{part_line + 1} carries a part attribute without "
                            "`#[cfg(test)]` on the same module: the part attribute stands under it"
                        )
                    continue
                name = (decl or opened).group(1)
                if decl:
                    target = self.resolve(path, name, explicit)
                    if not target:
                        continue
                    own = self.subtree(target)
                    body = None
                    size = sum(len(self.files[p]) for p in own)
                    tests = sum(1 for p in own for text in self.files[p] if TEST_ATTR.match(text))
                else:
                    end = index + 1
                    while end < len(lines) and depth_at[end] > 0:
                        end += 1
                    end = min(end + 1, len(lines))
                    body = (index, end)
                    own = set()
                    explicit_child = None
                    for text in lines[index + 1:end]:
                        attr = PATH_ATTR.match(text)
                        if attr:
                            explicit_child = attr.group(1)
                            continue
                        child_decl = MOD_DECL.match(text)
                        if child_decl:
                            for candidate in (
                                os.path.join(self.module_dir(path), name, child_decl.group(1) + ".rs"),
                                os.path.join(self.module_dir(path), name, child_decl.group(1), "mod.rs"),
                                os.path.normpath(os.path.join(os.path.dirname(path), explicit_child)) if explicit_child else "",
                            ):
                                if candidate in self.files:
                                    own |= self.subtree(candidate)
                        if text.strip() and not ATTR.match(text):
                            explicit_child = None
                    size = (end - index) + sum(len(self.files[p]) for p in own)
                    tests = sum(1 for text in lines[index:end] if TEST_ATTR.match(text))
                    tests += sum(1 for p in own for text in self.files[p] if TEST_ATTR.match(text))
                raw.append({
                    "path": path, "name": name, "gate_line": gate_line, "part_line": part_line, "decl_line": index, "part": part,
                    "own": own, "size": size, "tests": tests, "body": body,
                })
        # Outermost only: a module declared inside another candidate's files is part of it.
        owned = {}
        for candidate in sorted(raw, key=lambda c: -c["size"]):
            for path in candidate["own"]:
                owned.setdefault(path, candidate)
        self.candidates = []
        self.not_library = []
        for candidate in raw:
            if candidate["path"] in owned and owned[candidate["path"]] is not candidate:
                if candidate["part"] is not None:
                    raise SystemExit(
                        f"unit-test-parts: {self.rel(candidate['path'])}:{candidate['gate_line'] + 1} gates a module inside "
                        "another test module; only an outermost test module is gated"
                    )
                continue
            if candidate["tests"] == 0 and candidate["part"] is None:
                continue
            module = self.module_path.get(candidate["path"])
            if module is None:
                # Not a module of the library (a bin target's file, or a file
                # no top-level `mod` reaches): never gated, and not counted.
                if candidate["part"] is not None:
                    self.not_library.append(candidate)
                    candidate["key"] = f"{self.rel(candidate['path'])}:{candidate['name']}"
                continue
            candidate["module"] = "::".join([*module, candidate["name"]])
            candidate["key"] = f"{self.rel(candidate['path'])}:{candidate['name']}"
            self.candidates.append(candidate)
        self.owner_of_file = {}
        self.inline = {}
        for candidate in self.candidates:
            for path in candidate["own"]:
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

    def uses_of(self, candidate):
        """The sites outside the module's own lines that seem to name it."""
        name = candidate["name"]
        parent = candidate["path"]
        parent_name = os.path.basename(self.module_dir(parent))
        near = re.compile(r"(?:\bsuper::|\bself::|\bcrate::(?:\w+::)*)" + re.escape(name) + r"\b|(?<![:\w])" + re.escape(name) + r"::")
        if parent_name == os.path.basename(self.src):
            far = re.compile(r"\bcrate::" + re.escape(name) + r"\b")
            far_word = "crate"
        else:
            far = re.compile(r"\b" + re.escape(parent_name) + r"::" + re.escape(name) + r"\b")
            far_word = parent_name
        parent_files = self.subtree(parent)
        sites = []
        for path, lines in self.files.items():
            if path in candidate["own"] or name not in self.words[path]:
                continue
            if path in parent_files:
                pattern = near
            elif far_word in self.words[path]:
                pattern = far
            else:
                continue
            for index, line in enumerate(lines):
                if path == parent:
                    if index == candidate["decl_line"]:
                        continue
                    if candidate["body"] and candidate["body"][0] <= index < candidate["body"][1]:
                        continue
                if pattern.search(line) and not line.lstrip().startswith("//"):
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


def violations(tree):
    """Why the tree's gates are inconsistent (see the module docstring)."""
    found = []
    for candidate in tree.not_library:
        found.append(
            f"{candidate['key']} is gated to part {candidate['part']} but is not a module of the library "
            "(a bin target's tests run in the first part's row only): it must stay ungated"
        )
    for candidate in tree.candidates:
        part = candidate["part"]
        if part is not None and not 1 <= part <= tree.parts:
            found.append(f"{candidate['key']} is gated to part {part}; the list has {tree.parts} parts")
        if part is not None and id(candidate) in tree.outside:
            found.append(f"{candidate['key']} (part {part}) is named at {tree.outside[id(candidate)]}, outside every test module: it must stay ungated")
        for user_id in sorted(tree.users[id(candidate)], key=lambda i: tree.by_id[i]["key"]):
            user = tree.by_id[user_id]
            if part is not None and user["part"] != part:
                where = f"part {user['part']}" if user["part"] is not None else "every part"
                found.append(f"{user['key']} ({where}) names {candidate['key']} (part {part}): they must share a part, or {candidate['name']} must be ungated")
    ungated = sum(c["size"] for c in tree.candidates if c["part"] is None)
    if ungated > tree.config["ungated_lines_budget"]:
        found.append(
            f"the ungated test modules hold {ungated} lines, over the budget of {tree.config['ungated_lines_budget']}: "
            "they compile in every part; run `scripts/unit-test-parts.py apply`"
        )
    found.extend(unread_feature_lines(tree))
    return found


def unread_feature_lines(tree):
    """Source lines that name a split feature where this tool does not read one.

    The tool knows a gated module by its part attribute, and only the modules
    it knows are in the list and so in a later part's filter. A part attribute
    it cannot attach to a top-level `mod` (the module sits inside another
    item, a comment, a blank line or an attribute over several lines stands
    between the attribute and `mod`, the attribute is on another kind of
    item, or `mod NAME;` resolves to no file) would compile that code in one
    part and select its tests in none after the first. So every line outside
    a comment that names the split feature or a part feature must be the part
    attribute of a module the tool read, or a line of the crate root's lint
    attribute, which is compared whole.
    """
    names = re.compile(r'"(?:' + re.escape(tree.split) + "|" + re.escape(tree.prefix) + r'\d+)"')
    read = {(c["path"], c["part_line"]) for c in [*tree.candidates, *tree.not_library] if c["part_line"] is not None}
    root = os.path.join(tree.src, "lib.rs")
    lint = (
        '#![cfg_attr(all(feature="' + tree.split + '",not(all('
        + ",".join(f'feature="{tree.prefix}{part}"' for part in range(1, tree.parts + 1))
        + "))),allow(unused_imports,dead_code))]"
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
                f"{tree.rel(path)}:{index + 1} names a unit split feature where this tool reads none: a part attribute is one "
                "line directly under the `#[cfg(test)]` of a top-level `mod`, with only one-line attributes down to the `mod` "
                "line; anything else would compile in one part and run in no later part's row"
            )
    return found


def assign(tree, rebalance):
    """Each candidate's part after apply (None: ungated). Returns {id: part}."""
    share = tree.config["shared_min_users"]
    current = {id(c): (None if rebalance else c["part"]) for c in tree.candidates}
    current = {key: (part if part is None or 1 <= part <= tree.parts else None) for key, part in current.items()}
    pinned = dict(tree.outside)
    over_budget = sum(c["size"] for c in tree.candidates if current[id(c)] is None) > tree.config["ungated_lines_budget"]
    for candidate in tree.candidates:
        count = len(tree.users[id(candidate)])
        if count >= share and current[id(candidate)] is None:
            pinned.setdefault(id(candidate), f"shared by {count} test modules")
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
    lines = [f"crate lines: {total}; test modules: {len(tree.candidates)}, {sum(c['size'] for c in tree.candidates)} lines, {sum(c['tests'] for c in tree.candidates)} tests"]
    gated = sum(c["size"] for c in tree.candidates if parts_of[id(c)] is not None)
    for part in range(1, tree.parts + 1):
        mine = [c for c in tree.candidates if parts_of[id(c)] == part]
        size = sum(c["size"] for c in mine)
        lines.append(f"  part {part}: {len(mine)} modules, {size} lines, {sum(c['tests'] for c in mine)} tests; its build leaves out {gated - size} lines ({(gated - size) / total:.1%} of the crate)")
    ungated = [c for c in tree.candidates if parts_of[id(c)] is None]
    lines.append(f"  every part: {len(ungated)} modules, {sum(c['size'] for c in ungated)} lines, {sum(c['tests'] for c in ungated)} tests (budget {tree.config['ungated_lines_budget']} lines)")
    return lines


def main(argv):
    if len(argv) == 3 and argv[1] == "filter":
        # The nextest filter of a part's row, from the list alone (no scan):
        # nothing for the first part, the part's own modules for the others.
        with open(LIST, encoding="utf-8") as handle:
            config = json.load(handle)
        if not argv[2].isdigit() or not 1 <= int(argv[2]) <= config["parts"]:
            sys.stderr.write(f"unit-test-parts: part must be 1 to {config['parts']}\n")
            return 2
        modules = config["modules"].get(argv[2]) or []
        if int(argv[2]) > 1:
            if not modules:
                sys.stderr.write(f"unit-test-parts: the list holds no module for part {argv[2]}\n")
                return 1
            print(f"test(/^({'|'.join(modules)})::/)")
        return 0
    if len(argv) < 2 or argv[1] not in ("check", "apply", "plan"):
        sys.stderr.write("usage: unit-test-parts.py check | apply [--rebalance] | plan [--rebalance] [--list] | filter PART\n")
        return 2
    mode = argv[1]
    with open(LIST, encoding="utf-8") as handle:
        config = json.load(handle)
    tree = Tree(config)
    if mode == "check":
        found = violations(tree)
        now = {id(c): c["part"] for c in tree.candidates}
        if modules_by_part(tree, now) != config["modules"]:
            found.append(f"{os.path.relpath(LIST, ROOT)} `modules` is not the tree's gated modules by part; run `scripts/unit-test-parts.py apply`")
        for line in summary(tree, now):
            print(line)
        for item in found:
            sys.stderr.write(f"unit-test-parts: {item}\n")
        print("unit-test-parts: " + ("ok" if not found else f"{len(found)} problem(s)"))
        return 1 if found else 0
    rebalance = "--rebalance" in argv
    parts_of, pinned = assign(tree, rebalance)
    for line in summary(tree, parts_of):
        print(line)
    if "--list" in argv:
        for candidate in sorted(tree.candidates, key=lambda c: -c["size"]):
            part = parts_of[id(candidate)]
            why = f"  ({pinned[id(candidate)]})" if id(candidate) in pinned else ""
            print(f"  {'part ' + str(part) if part else 'every  '}  {candidate['size']:7d}  {candidate['tests']:4d} tests  {candidate['module']}{why}")
    # The edits, per file: a part attribute written under the module's
    # `#[cfg(test)]`, rewritten in place, or removed. Applied from the last
    # line up, so an inserted or removed line moves no line still to edit.
    edits = {}
    for candidate in tree.not_library:
        edits.setdefault(candidate["path"], []).append((candidate["gate_line"], candidate["part_line"], None))
    for candidate in tree.candidates:
        part = parts_of[id(candidate)]
        if part != candidate["part"]:
            edits.setdefault(candidate["path"], []).append((candidate["gate_line"], candidate["part_line"], part))
    changed = sum(len(items) for items in edits.values())
    touched = set(edits)
    if mode == "apply":
        for path, items in edits.items():
            lines = tree.files[path]
            for gate_line, part_line, part in sorted(items, reverse=True):
                indent = re.match(r"^(\s*)", lines[gate_line]).group(1)
                if part is None:
                    del lines[part_line]
                elif part_line is None:
                    lines.insert(gate_line + 1, tree.gate_text(indent, part))
                else:
                    lines[part_line] = tree.gate_text(indent, part)
    listed = modules_by_part(tree, parts_of)
    list_changed = listed != config["modules"]
    if mode == "apply":
        for path in touched:
            with open(path, "w", encoding="utf-8") as handle:
                handle.write("\n".join(tree.files[path]))
        if list_changed:
            config["modules"] = listed
            with open(LIST, "w", encoding="utf-8") as handle:
                json.dump(config, handle, indent=2)
                handle.write("\n")
        print(f"unit-test-parts: rewrote {changed} gate line(s) in {len(touched)} file(s); list {'rewritten' if list_changed else 'unchanged'}")
    else:
        print(f"unit-test-parts: apply would rewrite {changed} gate line(s); list {'would change' if list_changed else 'unchanged'}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
