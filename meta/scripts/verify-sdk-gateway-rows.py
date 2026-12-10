#!/usr/bin/env python3
"""Every Meta SDK test file that reaches a built rpc_gateway is a named case's
file or is listed with the reason it is not.

Meta's two SDK suites hold rows that start a built ``rpc_gateway``. Such a
row takes the gateway by name (``META_GATEWAY_BIN`` for Python,
``META_RPC_GATEWAY_BIN`` for TypeScript, or the lookup that finds a built
one) and is skipped where none is named. A suite run without a gateway
passes without those rows. So does a run with one in which a row was
skipped, renamed away or no longer collected, unless a lane NAMES the row
and fails without it:

- Python: ``_GATEWAY_CASES`` in ``sdk/python/tests/conftest.py``, required
  under ``--require-gateway-cases``, which ``make test-python`` passes;
- TypeScript: the gateway check, ``runGatewayCases`` in
  ``sdk/typescript/scripts/productization.cjs``, which the SDK
  productization row runs.

Those lanes build a gateway and run for a release candidate only. This check
builds nothing, and the root Makefile's ``ci-lanes-selftest`` runs it, which
is a job of every pull request. It reads the two test trees, the two lists of
named cases, ``scripts/sdk-gateway-rows.json`` and the two places that state
the TypeScript check's receipt, and holds them to each other:

- a test file that names the gateway variable or the lookup is a named
  case's file, or is listed in the JSON file with a class and a reason;
- a listed file exists and still reaches a gateway. It is not a named
  case's file as well, with one exception: a file of the class
  ``needs_more``, some of whose rows need more than a gateway, may have
  named cases for its rows that need a gateway alone. A lane then requires
  those rows and lets the file's other rows skip;
- a named case exists: a Python case is a test function of its file, a
  TypeScript case is a test title in one of the check's files, and every
  named file holds at least one named case. A case of a parametrized Python
  test carries its parameter in brackets, as its test id does
  (``test_x[first]``); the function is what is looked up, not the parameter.
  A TypeScript title is a whole string literal, or a template literal that
  gives the case when its placeholders are filled;
- the receipt of the TypeScript check states one count everywhere. The
  check prints ``TypeScript gateway acceptance: N named cases passed`` with
  the length of its list of cases. Two places state that line with the
  number written out, and a lane of a release candidate is the first to
  read either: the row that runs the check and compares what it prints
  (``crates/meerkat-meta/tests/sdk_productization.rs``), and the workflow
  step that reads that row's output (``.github/workflows/meta-ci.yml``,
  beside the meta directory). Here a case that is added to the list, or
  taken from it, without both numbers fails on its pull request.

A file is judged by its text, not by what it runs: the JSON file's class
``no_gateway_row`` is for a file that names the variable and starts no
gateway. ``--selftest`` runs the same check over small trees it writes and
fails unless each of these defects is reported and a consistent tree passes.
It checks each of its trees by a run of this script with ``--tree DIR``,
the option that checks a meta directory other than the one that holds this
script, and reads that run's exit status and output. The workflow is read
from beside the directory that is checked.

The limits of that reading. A test file reaches a gateway, for this check,
when its text names the variable or the lookup, or, in Python, when it
imports from a test file that does (``from .test_x import name``, at the top
of the file or inside a function, by a path of any length). A Python
test file is one that pytest collects by its default patterns, ``test_*.py``
and ``*_test.py``. The check does not see a gateway that a file reaches in
another way:

- through a helper it takes otherwise: from a module that is not a test
  file, by importing the test module itself (``import tests.test_x``,
  ``from . import test_x``), or, in TypeScript, from another test file;
- through a fixture of a ``conftest.py``;
- through a fixture host: a process the test starts, which reads the
  variable itself;
- through a path into the build tree that the test writes out.

A file that reaches a gateway in one of these ways is named or listed by
hand; nothing here asks for it.

A named case is held only so far. The check does not see whether a Python
case's parameter is one its test is given, or whether a TypeScript template
is filled as a registration fills it: a case with a parameter no test has,
or with a filling no registration gives, passes here and fails in its lane.
Nor does it see which rows of a ``needs_more`` file need more than a
gateway: a row of such a file that needs a gateway alone and is not named
passes here, and no lane requires it.
"""

from __future__ import annotations

import argparse
import ast
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

META = Path(__file__).resolve().parents[1]
LIST_NAME = "scripts/sdk-gateway-rows.json"
PYTHON_TESTS = "sdk/python/tests"
PYTHON_NAMED = f"{PYTHON_TESTS}/conftest.py"
TYPESCRIPT_SDK = "sdk/typescript"
TYPESCRIPT_TESTS = f"{TYPESCRIPT_SDK}/tests"
TYPESCRIPT_NAMED = f"{TYPESCRIPT_SDK}/scripts/productization.cjs"

# The receipt of the TypeScript gateway check: the line by which the check
# prints it, with the length of its list of cases, and the same line as a
# place states it, with the number written out.
RECEIPT_PRINTED = "console.log(`TypeScript gateway acceptance: ${cases.length} named cases passed`);"
RECEIPT_STATED = re.compile(r"TypeScript gateway acceptance: (\d+) named cases passed")
# The places that state it, by their paths from the meta directory: the row
# that runs the check and compares what it prints, and the workflow step
# that reads that row's output. The workflow lies beside the meta directory.
RECEIPT_ROW = "crates/meerkat-meta/tests/sdk_productization.rs"
RECEIPT_WORKFLOW = "../.github/workflows/meta-ci.yml"
RECEIPT_PLACES = (RECEIPT_ROW, RECEIPT_WORKFLOW)

# The classes a listed file may have. The JSON file's description says what
# each means; `not_named_yet` is the one a file leaves by being named.
CLASSES = ("no_gateway_row", "own_runner", "needs_more", "not_named_yet")

# How a test file reaches a gateway: by the variable (Python also by a name
# another test module made of it, `_GATEWAY_BIN`) or by the lookup module.
PYTHON_MARKER = re.compile(r"GATEWAY_BIN|gateway_lookup")
TYPESCRIPT_MARKER = re.compile(r"META_RPC_GATEWAY_BIN|gateway-lookup")

# The file names pytest collects by default; the suite sets no pattern of its own.
PYTHON_TEST_FILES = ("test_*.py", "*_test.py")


class Unreadable(Exception):
    """A list of named cases that this check cannot read."""


def python_readers(tests: Path) -> dict[str, str]:
    """The Python test files under `tests` that reach a gateway, with their text."""
    paths = {path for pattern in PYTHON_TEST_FILES for path in tests.rglob(pattern)}
    texts = {path.relative_to(tests).as_posix(): path.read_text(encoding="utf-8") for path in sorted(paths)}
    found = {name for name, text in texts.items() if PYTHON_MARKER.search(text)}
    # A test file that imports from one of those reaches a gateway too,
    # whatever the name it imports (`from .test_x import name`).
    stems = {Path(name).stem for name in found}
    imported = re.compile(r"^\s*from\s+[\w.]*?\b(\w+)\s+import\b", flags=re.M)
    found |= {name for name, text in texts.items() if stems & set(imported.findall(text))}
    return {name: texts[name] for name in sorted(found)}


def typescript_readers(tests: Path) -> dict[str, str]:
    """The TypeScript test files under `tests` that reach a gateway, with their text."""
    found = {}
    for path in sorted(tests.rglob("*.test.ts")):
        if "node_modules" in path.parts:
            continue
        text = path.read_text(encoding="utf-8")
        if TYPESCRIPT_MARKER.search(text):
            found[path.relative_to(tests).as_posix()] = text
    return found


def python_named(conftest: Path) -> dict[str, tuple[str, ...]]:
    """`_GATEWAY_CASES` of the Python suite: its files and their case names."""
    try:
        tree = ast.parse(conftest.read_text(encoding="utf-8"))
    except (OSError, SyntaxError) as error:
        raise Unreadable(f"{PYTHON_NAMED} cannot be read: {error}") from error
    for node in tree.body:
        if not (
            isinstance(node, ast.Assign)
            and len(node.targets) == 1
            and isinstance(node.targets[0], ast.Name)
            and node.targets[0].id == "_GATEWAY_CASES"
        ):
            continue
        try:
            value = ast.literal_eval(node.value)
        except ValueError as error:
            raise Unreadable(f"{PYTHON_NAMED}: _GATEWAY_CASES is not a literal: {error}") from error
        if not isinstance(value, dict) or not all(
            isinstance(file, str)
            and isinstance(cases, (tuple, list))
            and all(isinstance(case, str) for case in cases)
            for file, cases in value.items()
        ):
            raise Unreadable(f"{PYTHON_NAMED}: _GATEWAY_CASES is not a mapping of file names to case names")
        return {file: tuple(cases) for file, cases in value.items()}
    raise Unreadable(f"{PYTHON_NAMED} has no _GATEWAY_CASES")


def typescript_named(check: Path) -> tuple[list[str], list[str], str]:
    """The gateway check of the TypeScript suite: the files it runs, its case
    names, and the text of the function that runs them."""
    try:
        text = check.read_text(encoding="utf-8")
    except OSError as error:
        raise Unreadable(f"{TYPESCRIPT_NAMED} cannot be read: {error}") from error
    start = re.search(r"^function runGatewayCases\(\) \{$", text, flags=re.M)
    end = re.search(r"^\}$", text[start.end():], flags=re.M) if start else None
    if not start or not end:
        raise Unreadable(f"{TYPESCRIPT_NAMED} has no runGatewayCases function")
    body = text[start.end():start.end() + end.start()]
    files = re.findall(r'"tests/([^"]+\.test\.ts)"', body)
    block = re.search(r"const cases = \[\n(.*?)\n  \];", body, flags=re.S)
    if not files or not block:
        raise Unreadable(f"{TYPESCRIPT_NAMED}: runGatewayCases names no test file or has no `cases` list")
    cases = []
    for line in block.group(1).splitlines():
        entry = line.strip()
        if not entry or entry.startswith("//"):
            continue
        try:
            case = json.loads(entry.removesuffix(","))
        except ValueError:
            case = None
        if not isinstance(case, str):
            raise Unreadable(f"{TYPESCRIPT_NAMED}: a line of `cases` is not one string: {entry}")
        cases.append(case)
    return files, cases, body


def receipt_problems(meta: Path, body: str, count: int) -> list[str]:
    """The receipt of the TypeScript gateway check against the `count` of its
    cases: the check, whose function's text is `body`, prints the receipt
    with the length of its list, and every place that states the receipt
    states it with that count."""
    problems = []
    if RECEIPT_PRINTED not in body:
        problems.append(
            f"typescript: runGatewayCases in {TYPESCRIPT_NAMED} does not print its receipt with the length of "
            f"its list of cases: it holds no line {RECEIPT_PRINTED}"
        )
    for place in RECEIPT_PLACES:
        try:
            text = (meta / place).read_text(encoding="utf-8")
        except OSError as error:
            problems.append(
                f"typescript: {place}, which states the receipt of the gateway check, cannot be read: {error}"
            )
            continue
        stated = {int(number) for number in RECEIPT_STATED.findall(text)}
        if not stated:
            problems.append(
                f"typescript: {place} does not state the receipt of the gateway check "
                f"(TypeScript gateway acceptance: {count} named cases passed)"
            )
        for number in sorted(stated - {count}):
            problems.append(
                f"typescript: {place} states the receipt of the gateway check with {number} named cases, "
                f"and the check names {count}: state {count} there"
            )
    return problems


def read_list(path: Path, problems: list[str]) -> dict[str, dict[str, dict]]:
    """The listed files of each SDK. A malformed entry is a problem and is kept
    out, so that its file is reported as neither named nor listed."""
    listed: dict[str, dict[str, dict]] = {"python": {}, "typescript": {}}
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        problems.append(f"{LIST_NAME} cannot be read: {error}")
        return listed
    if not isinstance(data, dict) or set(data) != {"description", "python", "typescript"}:
        problems.append(f"{LIST_NAME} must hold exactly `description`, `python` and `typescript`")
        return listed
    for sdk in listed:
        entries = data[sdk]
        if not isinstance(entries, dict):
            problems.append(f"{LIST_NAME}: `{sdk}` is not a mapping of file names to entries")
            continue
        for file, entry in entries.items():
            if not isinstance(entry, dict) or set(entry) != {"class", "reason"}:
                problems.append(f"{sdk}: the entry of {file} in {LIST_NAME} must hold exactly `class` and `reason`")
            elif entry["class"] not in CLASSES:
                problems.append(
                    f"{sdk}: {file} is listed in {LIST_NAME} with the class {entry['class']!r}; "
                    f"the classes are {', '.join(CLASSES)}"
                )
            elif not isinstance(entry["reason"], str) or not entry["reason"].strip():
                problems.append(f"{sdk}: {file} is listed in {LIST_NAME} without a reason")
            else:
                listed[sdk][file] = entry
    return listed


def judge(
    sdk: str,
    tests: Path,
    readers: set[str],
    named: set[str],
    listed: dict[str, dict],
    names_cases: str,
    problems: list[str],
) -> None:
    """One SDK's files against its named cases and its listed files."""
    for file in sorted(readers - named - set(listed)):
        problems.append(
            f"{sdk}: {file} reaches a gateway and is neither a named case's file ({names_cases}) "
            f"nor listed in {LIST_NAME} with a class and a reason"
        )
    for file in sorted(named & set(listed)):
        # A file some of whose rows need more than a gateway may have named
        # cases for the rows that need a gateway alone. A file of any other
        # class is named or listed, not both.
        if listed[file]["class"] != "needs_more":
            problems.append(
                f"{sdk}: {file} is a named case's file and is still listed in {LIST_NAME} "
                f"with the class {listed[file]['class']}: only a needs_more file may be both"
            )
    for file in sorted(set(listed) - readers):
        state = "does not reach a gateway" if (tests / file).is_file() else "does not exist"
        problems.append(f"{sdk}: {file} is listed in {LIST_NAME} and {state}")
    for file in sorted(named):
        if not (tests / file).is_file():
            problems.append(f"{sdk}: {file} is named ({names_cases}) and does not exist")


def check(meta: Path) -> tuple[list[str], str]:
    """The problems of the tree under `meta`, and the summary of a tree without any."""
    problems: list[str] = []
    listed = read_list(meta / LIST_NAME, problems)
    parts = []

    tests = meta / PYTHON_TESTS
    readers = python_readers(tests)
    try:
        cases_of = python_named(meta / PYTHON_NAMED)
    except Unreadable as error:
        problems.append(str(error))
        cases_of = {}
    judge("python", tests, set(readers), set(cases_of), listed["python"], f"_GATEWAY_CASES in {PYTHON_NAMED}", problems)
    for file, cases in sorted(cases_of.items()):
        if not cases:
            problems.append(f"python: {file} is in _GATEWAY_CASES with no case")
        if not (tests / file).is_file():
            continue
        text = (tests / file).read_text(encoding="utf-8")
        for case in cases:
            # The case of a parametrized test names its parameter in brackets.
            function = case.split("[", 1)[0]
            if not re.search(rf"^\s*(?:async\s+)?def {re.escape(function)}\(", text, flags=re.M):
                problems.append(f"python: {file} defines no test {function}, which _GATEWAY_CASES names")
    parts.append(_summary("python", readers, cases_of, sum(len(cases) for cases in cases_of.values()), listed["python"]))

    tests = meta / TYPESCRIPT_TESTS
    readers = typescript_readers(tests)
    try:
        files, cases, body = typescript_named(meta / TYPESCRIPT_NAMED)
    except Unreadable as error:
        problems.append(str(error))
        files, cases, body = [], [], None
    judge(
        "typescript", tests, set(readers), set(files), listed["typescript"],
        f"runGatewayCases in {TYPESCRIPT_NAMED}", problems,
    )
    texts = {file: (tests / file).read_text(encoding="utf-8") for file in files if (tests / file).is_file()}
    for case in cases:
        if not any(_titles(text, case) for text in texts.values()):
            problems.append(f"typescript: no file of the gateway check holds a test titled {json.dumps(case)}")
    for file, text in sorted(texts.items()):
        if not any(_titles(text, case) for case in cases):
            problems.append(f"typescript: {file} is run by the gateway check and holds none of its named cases")
    parts.append(_summary("typescript", readers, files, len(cases), listed["typescript"]))
    # A list of cases that cannot be read has no count to hold a receipt to.
    if body is not None:
        problems += receipt_problems(meta, body, len(cases))
    parts.append(f"the TypeScript check's receipt states {len(cases)} cases in {len(RECEIPT_PLACES)} places")

    return problems, "Meta SDK gateway rows: " + "; ".join(parts)


_TEMPLATE = re.compile(r"`([^`\n]*\$\{[^`\n]*)`")
_PLACEHOLDER = re.compile(r"(\$\{[^}]*\})")


def _titles(text: str, case: str) -> bool:
    """Whether `text` holds `case` as a test title: a whole string literal, or
    a template literal that gives `case` when its placeholders are filled. A
    template with fewer than ten characters of its own is not taken: a bare
    placeholder would stand for every title."""
    if any(f"{quote}{case}{quote}" in text for quote in "\"'`"):
        return True
    for template in _TEMPLATE.findall(text):
        pieces = _PLACEHOLDER.split(template)
        if sum(len(piece) for piece in pieces[::2]) < 10:
            continue
        pattern = "".join(".+" if index % 2 else re.escape(piece) for index, piece in enumerate(pieces))
        if re.fullmatch(pattern, case):
            return True
    return False


def _summary(sdk: str, readers, named_files, case_count: int, listed: dict[str, dict]) -> str:
    classes = [entry["class"] for entry in listed.values()]
    counts = ", ".join(f"{classes.count(name)} {name}" for name in CLASSES if name in classes) or "none"
    # The listed files that are named cases' files as well: the rows of such
    # a file that need a gateway alone are named, the others are not.
    both = sum(1 for file in listed if file in named_files)
    in_part = f", {both} of them named in part" if both else ""
    return (
        f"{sdk}: {len(readers)} test files reach a gateway, {len(named_files)} named with "
        f"{case_count} cases, {len(listed)} listed ({counts}){in_part}"
    )


# --- self-test ---------------------------------------------------------------

_ENTRY = {"class": "not_named_yet", "reason": "Needs only a built gateway."}
# A file that is listed and named: one of its rows needs more than a gateway.
_MIXED = {"class": "needs_more", "reason": "One of its two rows needs more; the other is a named case."}


def _base() -> dict:
    """A consistent tree: every file that reaches a gateway is named or listed."""
    reader = 'import os\n_GATEWAY_BIN = os.environ.get("META_GATEWAY_BIN", "")\n\n\ndef {name}():\n    pass\n'
    return {
        "python": {
            "test_named_real_gateway.py": (
                reader.format(name="test_one")
                + '\n\n@pytest.mark.parametrize("kind", ["first", "second"])\ndef test_each(kind):\n    pass\n'
            ),
            "test_listed_real_gateway.py": reader.format(name="test_two"),
            # Reaches the gateway by another module's name for the variable.
            "test_through_import.py": "from .shared import _GATEWAY_BIN\n\n\nasync def test_three():\n    pass\n",
            "live/test_deep.py": reader.format(name="test_four"),
            "test_plain.py": "def test_five():\n    pass\n",
            # Imports from a test file that reaches no gateway: reaches none.
            "test_through_plain.py": "from .test_plain import thing\n\n\ndef test_nine():\n    pass\n",
            # Reaches the gateway by the lookup, without naming the variable.
            "test_through_lookup.py": (
                "from .gateway_lookup import find_gateway_as_written\n\n\ndef test_six():\n    pass\n"
            ),
            # Not a test file: the lookup itself.
            "gateway_lookup.py": 'import os\nNAME = os.environ.get("META_GATEWAY_BIN", "")\n',
            # A test file by pytest's second pattern.
            "other_real_gateway_test.py": reader.format(name="test_seven"),
            # Reaches the gateway by a helper of a test file that reaches one.
            "test_through_helper.py": (
                "from .shared import thing\nfrom .test_named_real_gateway import helper\n\n\n"
                "def test_eight():\n    pass\n"
            ),
            # One row needs a gateway alone and is named; the other needs
            # more, so the file is listed as well, as `needs_more`.
            "test_mixed_real_gateway.py": reader.format(name="test_alone") + "\n\ndef test_with_more():\n    pass\n",
        },
        "cases": {
            "test_named_real_gateway.py": ("test_one", "test_each[first]", "test_each[second]"),
            "test_mixed_real_gateway.py": ("test_alone",),
        },
        "typescript": {
            "named-real-gateway.test.ts": (
                'const gateway = process.env.META_RPC_GATEWAY_BIN;\nit("does the thing", { skip: !gateway }, () => {});\n'
                # One title template for two registrations, and a template
                # that is a bare placeholder and stands for no title.
                'for (const kind of ["a builder", "a customizer"]) {\n'
                "  it(`cuts the call of ${kind} at the limit`, { skip: !gateway }, () => {});\n"
                # A template whose own text follows its placeholder, and is
                # the ten characters a template needs at the least.
                "  it(`${kind} goes away`, { skip: !gateway }, () => {});\n}\n"
                "const label = `${gateway}`;\n"
            ),
            "listed-real-gateway.test.ts": (
                'const gateway = process.env.META_RPC_GATEWAY_BIN;\nit("does another thing", { skip: !gateway }, () => {});\n'
            ),
            # Reaches the gateway by the lookup, without naming the variable.
            "through-lookup.test.ts": 'import { findBuiltGateway } from "./gateway-lookup.js";\nit("looks", () => {});\n',
            "nested/deep-real-gateway.test.ts": (
                'const gateway = process.env.META_RPC_GATEWAY_BIN;\nit("does a deep thing", { skip: !gateway }, () => {});\n'
            ),
            "plain.test.ts": 'it("needs nothing", () => {});\n',
            # Not a test file: the lookup itself.
            "gateway-lookup.ts": "export const NAME = process.env.META_RPC_GATEWAY_BIN;\n",
            # One row needs a gateway alone and is named; the other needs
            # more, so the file is listed as well, as `needs_more`.
            "mixed-real-gateway.test.ts": (
                'const gateway = process.env.META_RPC_GATEWAY_BIN;\nit("does a thing alone", { skip: !gateway }, () => {});\n'
                'it("does a thing with more", { skip: !gateway || !process.env.MORE }, () => {});\n'
            ),
        },
        "check_files": ["named-real-gateway.test.ts", "mixed-real-gateway.test.ts"],
        "check_cases": [
            "does the thing",
            "cuts the call of a builder at the limit",
            "cuts the call of a customizer at the limit",
            "a builder goes away",
            "a customizer goes away",
            "does a thing alone",
        ],
        "check": None,
        # The line by which the check prints its receipt.
        "printed": RECEIPT_PRINTED,
        # The places that state the receipt, each with the count of
        # `check_cases` where its text says `{count}`. A place that is None
        # is not written.
        "stated": {
            RECEIPT_ROW: 'const RECEIPT: &str = "TypeScript gateway acceptance: {count} named cases passed";\n',
            RECEIPT_WORKFLOW: (
                "          need 1 '^ *TypeScript gateway acceptance: {count} named cases passed$'\n"
                # The receipt of another check, with a count of its own.
                "          need 1 '^ *Python gateway acceptance: 4 named cases passed$'\n"
            ),
        },
        "list": {
            "description": ["A list for the self-test."],
            "python": {
                "test_listed_real_gateway.py": dict(_ENTRY),
                "test_through_import.py": dict(_ENTRY),
                "live/test_deep.py": {"class": "own_runner", "reason": "Run by its own runner."},
                "test_through_lookup.py": {"class": "no_gateway_row", "reason": "Rows of the lookup."},
                "other_real_gateway_test.py": dict(_ENTRY),
                "test_through_helper.py": dict(_ENTRY),
                "test_mixed_real_gateway.py": dict(_MIXED),
            },
            "typescript": {
                "listed-real-gateway.test.ts": dict(_ENTRY),
                "through-lookup.test.ts": {"class": "no_gateway_row", "reason": "Rows of the lookup."},
                "nested/deep-real-gateway.test.ts": {"class": "own_runner", "reason": "Run by its own runner."},
                "mixed-real-gateway.test.ts": dict(_MIXED),
            },
        },
        "list_text": None,
    }


def _write(root: Path, spec: dict) -> None:
    """Writes the tree of `spec` with `root` as its meta directory. The
    workflow goes beside `root`, so a tree has a directory of its own above
    its meta directory."""

    def put(path: Path, text: str) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    for name, text in spec["python"].items():
        put(root / PYTHON_TESTS / name, text)
    cases = spec["cases"]
    put(root / PYTHON_NAMED, "import os\n" + ("" if cases is None else f"\n_GATEWAY_CASES = {cases!r}\n"))
    for name, text in spec["typescript"].items():
        put(root / TYPESCRIPT_TESTS / name, text)
    check_text = spec["check"]
    if check_text is None:
        check_text = (
            "function runGatewayCases() {\n  const output = spawnSync(process.execPath, [\n    \"--test\",\n"
            + "".join(f'    "tests/{name}",\n' for name in spec["check_files"])
            + "  ]);\n  const cases = [\n"
            + "".join(f"    {json.dumps(case)},\n" for case in spec["check_cases"])
            + "  ];\n  " + spec["printed"] + "\n}\n\nasync function run() {}\n"
        )
    put(root / TYPESCRIPT_NAMED, check_text)
    for place, text in spec["stated"].items():
        if text is not None:
            put(root / place, text.replace("{count}", str(len(spec["check_cases"]))))
    list_text = spec["list_text"]
    put(root / LIST_NAME, json.dumps(spec["list"], indent=2) if list_text is None else list_text)


def _defects() -> list[tuple[str, callable, str]]:
    """Each defect: its name, the change that makes it in a consistent tree,
    and a piece of the report it must draw."""

    def unlisted_python(spec):
        del spec["list"]["python"]["test_listed_real_gateway.py"]

    def unlisted_import(spec):
        del spec["list"]["python"]["test_through_import.py"]

    def unlisted_deep(spec):
        del spec["list"]["python"]["live/test_deep.py"]

    def unlisted_python_lookup(spec):
        del spec["list"]["python"]["test_through_lookup.py"]

    def unlisted_second_pattern(spec):
        del spec["list"]["python"]["other_real_gateway_test.py"]

    def unlisted_helper(spec):
        del spec["list"]["python"]["test_through_helper.py"]

    def unlisted_helper_in_a_function(spec):
        spec["python"]["test_through_inner.py"] = (
            "def test_ten():\n    from .test_named_real_gateway import helper\n\n    helper()\n"
        )

    def unlisted_helper_by_a_path(spec):
        spec["python"]["test_through_path.py"] = "from .live.test_deep import helper\n\n\ndef test_eleven():\n    pass\n"

    def named_and_listed(spec):
        spec["list"]["python"]["test_named_real_gateway.py"] = dict(_ENTRY)

    def named_and_listed_without_a_gateway_row(spec):
        spec["list"]["python"]["test_mixed_real_gateway.py"]["class"] = "no_gateway_row"

    def named_and_listed_for_its_own_runner(spec):
        spec["list"]["typescript"]["mixed-real-gateway.test.ts"]["class"] = "own_runner"

    def listed_and_gone(spec):
        spec["list"]["python"]["test_gone.py"] = dict(_ENTRY)

    def listed_without_a_gateway(spec):
        spec["list"]["python"]["test_plain.py"] = dict(_ENTRY)

    def unknown_class(spec):
        spec["list"]["python"]["test_listed_real_gateway.py"]["class"] = "later"

    def no_reason(spec):
        spec["list"]["typescript"]["listed-real-gateway.test.ts"]["reason"] = "  "

    def extra_key(spec):
        spec["list"]["typescript"]["listed-real-gateway.test.ts"]["owner"] = "someone"

    def case_not_defined(spec):
        spec["cases"]["test_named_real_gateway.py"] = ("test_one", "test_renamed_away")

    def parametrized_case_not_defined(spec):
        spec["cases"]["test_named_real_gateway.py"] = ("test_one", "test_each_gone[first]")

    def no_case(spec):
        spec["cases"]["test_named_real_gateway.py"] = ()

    def named_file_gone(spec):
        spec["cases"]["test_absent_real_gateway.py"] = ("test_six",)

    def no_cases_table(spec):
        spec["cases"] = None

    def unlisted_typescript(spec):
        del spec["list"]["typescript"]["listed-real-gateway.test.ts"]

    def unlisted_lookup(spec):
        del spec["list"]["typescript"]["through-lookup.test.ts"]

    def unlisted_nested_typescript(spec):
        del spec["list"]["typescript"]["nested/deep-real-gateway.test.ts"]

    def title_gone(spec):
        spec["check_cases"].append("does a thing no file holds")

    def title_only_in_part(spec):
        spec["check_cases"] = ["does the", "does a thing alone"]

    def title_only_part_of_a_template(spec):
        spec["check_cases"] = ["does the thing", "cuts the call of a builder", "does a thing alone"]

    def title_goes_on_after_a_template(spec):
        spec["check_cases"].append("cuts the call of a builder at the limit and more")

    def title_fills_a_placeholder_with_nothing(spec):
        spec["check_cases"].append("cuts the call of  at the limit")

    def title_from_a_template_with_too_little_text(spec):
        # Nine characters of its own, one fewer than a template needs.
        spec["typescript"]["named-real-gateway.test.ts"] += (
            "it(`${kind} is short`, { skip: !gateway }, () => {});\n"
        )
        spec["check_cases"].append("a builder is short")

    def title_differs_where_a_template_has_a_full_stop(spec):
        # A template's own text is taken as it is written, not as a pattern.
        spec["typescript"]["named-real-gateway.test.ts"] += (
            "it(`${kind} ends here.`, { skip: !gateway }, () => {});\n"
        )
        spec["check_cases"].append("a builder ends here!")

    def check_file_without_a_case(spec):
        del spec["list"]["typescript"]["listed-real-gateway.test.ts"]
        spec["check_files"].append("listed-real-gateway.test.ts")

    def check_file_gone(spec):
        spec["check_files"].append("absent-real-gateway.test.ts")

    def no_check_function(spec):
        spec["check"] = "async function run() {}\n"

    def case_list_not_strings(spec):
        spec["check"] = (
            'function runGatewayCases() {\n  run(["tests/named-real-gateway.test.ts"]);\n'
            "  const cases = [\n    title,\n  ];\n}\n"
        )

    def list_not_json(spec):
        spec["list_text"] = "{ not json"

    def list_without_an_sdk(spec):
        del spec["list"]["typescript"]

    def case_added_and_no_count_follows(spec):
        spec["typescript"]["named-real-gateway.test.ts"] += 'it("does one thing more", { skip: !gateway }, () => {});\n'
        spec["check_cases"].append("does one thing more")
        for place in RECEIPT_PLACES:
            spec["stated"][place] = spec["stated"][place].replace("{count}", "6")

    def row_states_a_case_fewer(spec):
        spec["stated"][RECEIPT_ROW] = spec["stated"][RECEIPT_ROW].replace("{count}", "5")

    def workflow_states_a_case_more(spec):
        spec["stated"][RECEIPT_WORKFLOW] = spec["stated"][RECEIPT_WORKFLOW].replace("{count}", "7")

    def workflow_states_the_receipt_twice(spec):
        # The first statement has the count of the list, the second has not.
        spec["stated"][RECEIPT_WORKFLOW] += spec["stated"][RECEIPT_WORKFLOW].replace("{count}", "5")

    def row_states_the_receipt_twice(spec):
        # The second statement has the count of the list, the first has not.
        spec["stated"][RECEIPT_ROW] = spec["stated"][RECEIPT_ROW].replace("{count}", "7") + spec["stated"][RECEIPT_ROW]

    def row_states_no_receipt(spec):
        spec["stated"][RECEIPT_ROW] = 'const RECEIPT: &str = "TypeScript gateway acceptance passed";\n'

    def workflow_states_no_count(spec):
        spec["stated"][RECEIPT_WORKFLOW] = (
            "          need 1 '^ *TypeScript gateway acceptance: [0-9]+ named cases passed$'\n"
        )

    def row_gone(spec):
        spec["stated"][RECEIPT_ROW] = None

    def workflow_gone(spec):
        spec["stated"][RECEIPT_WORKFLOW] = None

    def receipt_printed_with_a_number(spec):
        spec["printed"] = 'console.log("TypeScript gateway acceptance: 6 named cases passed");'

    def receipt_printed_by_another_function(spec):
        spec["check"] = (
            'function runGatewayCases() {\n  run(["tests/named-real-gateway.test.ts", "tests/mixed-real-gateway.test.ts"]);\n'
            "  const cases = [\n"
            + "".join(f"    {json.dumps(case)},\n" for case in spec["check_cases"])
            + "  ];\n  return cases;\n}\n\nasync function run() {\n  " + RECEIPT_PRINTED + "\n}\n"
        )

    return [
        ("a Python file that names the variable is neither named nor listed", unlisted_python,
         "python: test_listed_real_gateway.py reaches a gateway and is neither"),
        ("a Python file that imports another module's name for the variable", unlisted_import,
         "python: test_through_import.py reaches a gateway and is neither"),
        ("a Python file in a directory under the tests", unlisted_deep,
         "python: live/test_deep.py reaches a gateway and is neither"),
        ("a Python file that imports the lookup", unlisted_python_lookup,
         "python: test_through_lookup.py reaches a gateway and is neither"),
        ("a Python test file by pytest's second pattern", unlisted_second_pattern,
         "python: other_real_gateway_test.py reaches a gateway and is neither"),
        ("a Python file that imports a helper of a test file that reaches a gateway", unlisted_helper,
         "python: test_through_helper.py reaches a gateway and is neither"),
        ("a Python file that imports such a helper inside a function", unlisted_helper_in_a_function,
         "python: test_through_inner.py reaches a gateway and is neither"),
        ("a Python file that imports such a helper by a longer path", unlisted_helper_by_a_path,
         "python: test_through_path.py reaches a gateway and is neither"),
        ("a named file is still listed as not named yet", named_and_listed,
         "python: test_named_real_gateway.py is a named case's file and is still listed in "
         "scripts/sdk-gateway-rows.json with the class not_named_yet: only a needs_more file may be both"),
        ("a named file is listed as one that starts no gateway", named_and_listed_without_a_gateway_row,
         "python: test_mixed_real_gateway.py is a named case's file and is still listed in "
         "scripts/sdk-gateway-rows.json with the class no_gateway_row: only a needs_more file may be both"),
        ("a named file is listed as one its own runner runs", named_and_listed_for_its_own_runner,
         "typescript: mixed-real-gateway.test.ts is a named case's file and is still listed in "
         "scripts/sdk-gateway-rows.json with the class own_runner: only a needs_more file may be both"),
        ("a listed file does not exist", listed_and_gone, "python: test_gone.py is listed in scripts/sdk-gateway-rows.json and does not exist"),
        ("a listed file reaches no gateway", listed_without_a_gateway,
         "python: test_plain.py is listed in scripts/sdk-gateway-rows.json and does not reach a gateway"),
        ("an entry has an unknown class", unknown_class, "with the class 'later'"),
        ("an entry has no reason", no_reason, "typescript: listed-real-gateway.test.ts is listed in scripts/sdk-gateway-rows.json without a reason"),
        ("an entry has another key", extra_key, "must hold exactly `class` and `reason`"),
        ("an entry that is not well formed does not list its file", extra_key,
         "typescript: listed-real-gateway.test.ts reaches a gateway and is neither"),
        ("a Python named case is not a test of its file", case_not_defined,
         "python: test_named_real_gateway.py defines no test test_renamed_away"),
        ("a parametrized Python named case whose function is not a test of its file", parametrized_case_not_defined,
         "python: test_named_real_gateway.py defines no test test_each_gone, which"),
        ("a Python named file has no case", no_case, "python: test_named_real_gateway.py is in _GATEWAY_CASES with no case"),
        ("a Python named file does not exist", named_file_gone,
         "python: test_absent_real_gateway.py is named (_GATEWAY_CASES in sdk/python/tests/conftest.py) and does not exist"),
        ("the Python suite has no table of named cases", no_cases_table, "sdk/python/tests/conftest.py has no _GATEWAY_CASES"),
        ("a TypeScript file that names the variable is neither named nor listed", unlisted_typescript,
         "typescript: listed-real-gateway.test.ts reaches a gateway and is neither"),
        ("a TypeScript file that imports the lookup", unlisted_lookup,
         "typescript: through-lookup.test.ts reaches a gateway and is neither"),
        ("a TypeScript file in a directory under the tests", unlisted_nested_typescript,
         "typescript: nested/deep-real-gateway.test.ts reaches a gateway and is neither"),
        ("a TypeScript named case is a title of no file", title_gone,
         'typescript: no file of the gateway check holds a test titled "does a thing no file holds"'),
        ("a TypeScript named case is only a part of a title", title_only_in_part,
         'typescript: no file of the gateway check holds a test titled "does the"'),
        ("a TypeScript named case fills only a part of a title template", title_only_part_of_a_template,
         'typescript: no file of the gateway check holds a test titled "cuts the call of a builder"'),
        ("a TypeScript named case goes on after its title template ends", title_goes_on_after_a_template,
         'typescript: no file of the gateway check holds a test titled "cuts the call of a builder at the limit and more"'),
        ("a TypeScript named case fills a placeholder with nothing", title_fills_a_placeholder_with_nothing,
         'typescript: no file of the gateway check holds a test titled "cuts the call of  at the limit"'),
        ("a TypeScript named case fills a template with nine characters of its own",
         title_from_a_template_with_too_little_text,
         'typescript: no file of the gateway check holds a test titled "a builder is short"'),
        ("a TypeScript named case differs where its template has a full stop",
         title_differs_where_a_template_has_a_full_stop,
         'typescript: no file of the gateway check holds a test titled "a builder ends here!"'),
        ("a file of the check holds none of its cases", check_file_without_a_case,
         "typescript: listed-real-gateway.test.ts is run by the gateway check and holds none of its named cases"),
        ("a file of the check does not exist", check_file_gone, "typescript: absent-real-gateway.test.ts is named"),
        ("the check has no gateway function", no_check_function, "has no runGatewayCases function"),
        ("the check's case list holds something that is not a string", case_list_not_strings,
         "a line of `cases` is not one string: title,"),
        ("the list is not JSON", list_not_json, "scripts/sdk-gateway-rows.json cannot be read"),
        ("the list lacks an SDK", list_without_an_sdk, "must hold exactly `description`, `python` and `typescript`"),
        ("a case is added to the check and the row's count stays", case_added_and_no_count_follows,
         f"typescript: {RECEIPT_ROW} states the receipt of the gateway check with 6 named cases, "
         "and the check names 7: state 7 there"),
        ("a case is added to the check and the workflow's count stays", case_added_and_no_count_follows,
         f"typescript: {RECEIPT_WORKFLOW} states the receipt of the gateway check with 6 named cases, "
         "and the check names 7: state 7 there"),
        ("the row states a case fewer than the check names", row_states_a_case_fewer,
         f"typescript: {RECEIPT_ROW} states the receipt of the gateway check with 5 named cases, "
         "and the check names 6: state 6 there"),
        ("the workflow states a case more than the check names", workflow_states_a_case_more,
         f"typescript: {RECEIPT_WORKFLOW} states the receipt of the gateway check with 7 named cases, "
         "and the check names 6: state 6 there"),
        ("the workflow states the receipt twice and the second count differs", workflow_states_the_receipt_twice,
         f"typescript: {RECEIPT_WORKFLOW} states the receipt of the gateway check with 5 named cases, "
         "and the check names 6: state 6 there"),
        ("the row states the receipt twice and the first count differs", row_states_the_receipt_twice,
         f"typescript: {RECEIPT_ROW} states the receipt of the gateway check with 7 named cases, "
         "and the check names 6: state 6 there"),
        ("the row states no receipt", row_states_no_receipt,
         f"typescript: {RECEIPT_ROW} does not state the receipt of the gateway check "
         "(TypeScript gateway acceptance: 6 named cases passed)"),
        ("the workflow states the receipt with no count", workflow_states_no_count,
         f"typescript: {RECEIPT_WORKFLOW} does not state the receipt of the gateway check "
         "(TypeScript gateway acceptance: 6 named cases passed)"),
        ("the row does not exist", row_gone,
         f"typescript: {RECEIPT_ROW}, which states the receipt of the gateway check, cannot be read"),
        ("the workflow does not exist", workflow_gone,
         f"typescript: {RECEIPT_WORKFLOW}, which states the receipt of the gateway check, cannot be read"),
        ("the check prints its receipt with a number", receipt_printed_with_a_number,
         "does not print its receipt with the length of its list of cases"),
        ("another function of the check prints the receipt", receipt_printed_by_another_function,
         "does not print its receipt with the length of its list of cases"),
    ]


def _run(*arguments: str) -> tuple[int, str, str]:
    """What a run of this script with `arguments` does: its exit status,
    what it prints, and what it prints to the error stream. The run is a
    process of its own, so that the status is the one a caller gets."""
    run = subprocess.run(
        [sys.executable, str(Path(__file__).resolve()), *arguments],
        capture_output=True,
        encoding="utf-8",
        check=False,
    )
    return run.returncode, run.stdout, run.stderr


def _reported(root: Path) -> tuple[int, str, str]:
    """What a run of this script does with the tree under `root`."""
    return _run("--tree", str(root))


def selftest() -> int:
    failures = []
    # The status is read from the run, not taken from what the run printed:
    # a run that ends over an option the script does not have has status 2.
    status, _, errors = _run("--no-such-option")
    if status != 2 or not errors:
        failures.append(f"a run with an option the script does not have: the exit status is {status}")
    with tempfile.TemporaryDirectory(prefix="meta-sdk-gateway-rows-") as scratch:
        # Each tree is a meta directory under a directory of its own, which
        # holds the tree's workflow beside it.
        root = Path(scratch) / "consistent" / "meta"
        _write(root, _base())
        status, printed, errors = _reported(root)
        if status != 0 or errors:
            failures.append(f"the consistent tree: the exit status is {status} and the reports are {errors!r}")
        expected = (
            "Meta SDK gateway rows: python: 8 test files reach a gateway, 2 named with 4 cases, 7 listed "
            "(1 no_gateway_row, 1 own_runner, 1 needs_more, 4 not_named_yet), 1 of them named in part; "
            "typescript: 5 test files reach a gateway, 2 named with 6 cases, 4 listed "
            "(1 no_gateway_row, 1 own_runner, 1 needs_more, 1 not_named_yet), 1 of them named in part; "
            "the TypeScript check's receipt states 6 cases in 2 places\n"
        )
        if printed != expected:
            failures.append(f"the consistent tree's summary is {printed!r}")
        defects = _defects()
        for number, (name, change, piece) in enumerate(defects):
            spec = _base()
            change(spec)
            root = Path(scratch) / f"defect-{number}" / "meta"
            _write(root, spec)
            status, _, errors = _reported(root)
            if status == 0:
                failures.append(f"{name}: the exit status is 0")
            if piece not in errors:
                failures.append(f"{name}: no report holds {piece!r}; the reports were {errors!r}")
    for failure in failures:
        print(f"error: {failure}", file=sys.stderr)
    if failures:
        # Leaves here: the self-test's own failure does not pass through the
        # entry below, whose exit status is one of the things it holds.
        sys.exit(1)
    print(f"Meta SDK gateway rows self-test: the consistent tree passed and each of {len(defects)} defects was reported")
    return 0


def report(meta: Path) -> int:
    """Checks the tree under `meta`, prints its problems or its summary, and
    returns the exit status of the check: 1 for a tree with a problem."""
    problems, summary = check(meta)
    if problems:
        for problem in problems:
            print(f"error: {problem}", file=sys.stderr)
        print(
            f"{len(problems)} problem(s). For a file that is neither named nor listed: name its cases where its "
            f"SDK names them, or list it in meta/{LIST_NAME} with a class ({', '.join(CLASSES)}) and a reason.",
            file=sys.stderr,
        )
        return 1
    print(summary)
    return 0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(
        description="Check that every Meta SDK test file that reaches a built rpc_gateway is a named case's "
        f"file or is listed in meta/{LIST_NAME} with a class and a reason."
    )
    parser.add_argument("--selftest", action="store_true", help="run the check over trees with one defect each")
    parser.add_argument(
        "--tree", type=Path, default=META, metavar="DIR",
        help="the meta directory to check (default: the one that holds this script)",
    )
    args = parser.parse_args(argv)
    return selftest() if args.selftest else report(args.tree)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
