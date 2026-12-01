#!/usr/bin/env python3
"""Self-test of scripts/unit-test-parts.py's `check`, on a fixture crate.

Run by scripts/ci-cargo-lanes-selftest.mjs (`make ci-lanes-selftest`). It builds
a small crate with two gated unit-test modules and the list that matches it,
and proves that `check`:
  - accepts the fixture, a comment that names a split feature, and the crate
    root's lint attribute as rustfmt may wrap it;
  - refuses every part attribute it cannot read as the gate of a top-level
    `mod`: one on a function, on a module inside another module, on a
    `mod NAME;` that resolves to no file, on a module with an attribute over
    several lines before `mod`; another cfg that names the split feature; and
    a lint attribute that does not name every part of the list.
Such an attribute would compile its code in one part while no later part's
row selects its tests, so a pass here would be a test that runs nowhere.
"""
import contextlib
import importlib.util
import io
import json
import os
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))

LINT = """#![cfg_attr(
    all(
        feature = "unit-split",
        not(all(
            feature = "unit-part-1",
            feature = "unit-part-2"
        ))
    ),
    allow(unused_imports, dead_code)
)]
"""

LIB = LINT + """
pub mod plain;

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod one_tests;

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod two_tests;
"""

TESTS = """#[test]
fn runs() {}
"""

GATE = '#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]'
REFUSAL = "names a unit split feature where this tool reads none"


def load():
    # No bytecode beside the tool: this runs in checkouts that must stay clean.
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("unit_test_parts", os.path.join(HERE, "unit-test-parts.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def check(tool, lib, extra=None):
    """Run `check` on the fixture with this lib.rs; return (exit code, output)."""
    with tempfile.TemporaryDirectory(prefix="unit-test-parts-selftest.") as root:
        src = os.path.join(root, "crate", "src")
        os.makedirs(src)
        os.makedirs(os.path.join(root, "ci"))
        files = {"lib.rs": lib, "plain.rs": "pub fn plain() {}\n", "one_tests.rs": TESTS, "two_tests.rs": TESTS, **(extra or {})}
        for name, text in files.items():
            with open(os.path.join(src, name), "w", encoding="utf-8") as handle:
                handle.write(text)
        listing = {
            "package": "fixture",
            "source": "crate/src",
            "split_feature": "unit-split",
            "part_feature_prefix": "unit-part-",
            "parts": 2,
            "shared_min_users": 12,
            "ungated_lines_budget": 1000,
            "modules": {"1": ["one_tests"], "2": ["two_tests"]},
        }
        with open(os.path.join(root, "ci", "parts.json"), "w", encoding="utf-8") as handle:
            json.dump(listing, handle)
        tool.ROOT = root
        tool.LIST = os.path.join(root, "ci", "parts.json")
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            try:
                code = tool.main(["unit-test-parts.py", "check"])
            except SystemExit as stop:
                code = 1
                out.write(str(stop))
        return code, out.getvalue()


def main():
    tool = load()
    failures = []

    def accepted(name, lib, extra=None):
        code, said = check(tool, lib, extra)
        if code != 0 or "unit-test-parts: ok" not in said:
            failures.append(f"{name}: check must accept it, exit {code}: {said.strip()[-400:]}")

    def refused(name, lib, line, extra=None):
        code, said = check(tool, lib, extra)
        where = f"lib.rs:{line} {REFUSAL}"
        if code != 1 or where not in said:
            failures.append(f"{name}: check must refuse lib.rs:{line}, exit {code}: {said.strip()[-400:]}")

    lines = LIB.count("\n")
    accepted("the fixture", LIB)
    accepted("a comment that names a part feature", LIB + '// built with feature = "unit-part-2" in CI\n')
    accepted(
        "the lint attribute with trailing commas",
        LIB.replace('feature = "unit-part-2"\n', 'feature = "unit-part-2",\n').replace("allow(unused_imports, dead_code)\n", "allow(unused_imports, dead_code),\n"),
    )
    refused("a part attribute on a function", LIB + f"\n#[cfg(test)]\n{GATE}\nfn stray() {{}}\n", lines + 3)
    refused(
        "a gated module inside another module",
        LIB + f"\nmod wrapper {{\n    #[cfg(test)]\n    {GATE}\n    mod inner_tests {{\n        #[test]\n        fn runs() {{}}\n    }}\n}}\n",
        lines + 4,
    )
    refused("a gated mod that resolves to no file", LIB + f"\n#[cfg(test)]\n{GATE}\nmod no_such_file_tests;\n", lines + 3)
    refused(
        "an attribute over several lines before mod",
        LIB + f"\n#[cfg(test)]\n{GATE}\n#[allow(\n    dead_code\n)]\nmod three_tests;\n",
        lines + 3,
        {"three_tests.rs": TESTS},
    )
    refused("another cfg that names the split feature", LIB + '\n#[cfg(feature = "unit-split")]\nconst STRAY: u8 = 0;\n', lines + 2)
    refused("a lint attribute that leaves a part out", LIB.replace('            feature = "unit-part-1",\n', ""), 3)

    for failure in failures:
        sys.stderr.write(f"unit-test-parts-selftest: {failure}\n")
    if failures:
        return 1
    print("unit-test-parts-selftest: 9 cases hold")
    return 0


if __name__ == "__main__":
    sys.exit(main())
