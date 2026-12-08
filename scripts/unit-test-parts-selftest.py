#!/usr/bin/env python3
"""Self-test of scripts/unit-test-parts.py, on fixture crates.

Run by scripts/ci-cargo-lanes-selftest.mjs (`make ci-lanes-selftest`). Each
case builds a small crate with two gated unit-test modules and its list,
adds what the case is about, and runs the tool on it. The cases prove that
the tool:
  - reads a test module whatever stands above its `mod` line: an attribute
    over several lines, comments and blank lines, a test attribute that says
    more than `test`, an inline module around it, a file declared inside an
    inline module, a test under an attribute over several lines; and that it
    counts a test module that holds no test (test support) in every part;
  - stops on every module it cannot read (inside a macro or a block, a file
    it does not find, a file loaded twice or reached by nothing, a module
    made test-only by an inner attribute or a `cfg_attr`, a test attribute
    that shares its line), in check, plan and apply: a test module it does
    not read would compile in every part and be counted nowhere;
  - refuses every part attribute it cannot read as the gate of a test module
    (on a function, on a module that is no test module, in a bin target),
    another cfg that names the split feature, and a lint attribute that does
    not name every part of the list: such an attribute would compile its
    code in one part while no later part's row selects its tests;
  - writes, with `apply`, the part attribute under the test attribute of a
    module with an attribute over several lines, removes one from a module
    inside a test module, and then rests: check passes, plan changes nothing;
  - keeps the package free of test module files: check refuses one the
    manifest's `[package] exclude` does not name (declared on its own line,
    inside a test module, or behind a feature), an excluded file that a
    build of the package reads, and an include of a test module file from
    code outside every test module; apply writes the missing lines in order;
    a stated reason keeps a file in the package.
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
SEVERAL_LINES = "#[allow(\n    dead_code\n)]\n"


def load():
    # No bytecode beside the tool: this runs in checkouts that must stay clean.
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("unit_test_parts", os.path.join(HERE, "unit-test-parts.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


MANIFEST = """[package]
name = "fixture"
version = "0.0.0"
edition = "2024"
# What the package leaves out.
exclude = [
EXCLUDED]

[dependencies]
"""


def manifest(excluded):
    """The fixture crate's manifest with this `[package] exclude` list."""
    return MANIFEST.replace("EXCLUDED", "".join(f'    "{entry}",\n' for entry in excluded))


class Crate:
    """A fixture crate with its part list, and the tool run on it."""

    def __init__(self, tool, lib, extra=None, modules=None, budget=1000, excluded=None, cargo=None, stated=None):
        self.tool = tool
        self.home = tempfile.TemporaryDirectory(prefix="unit-test-parts-selftest.")
        self.src = os.path.join(self.home.name, "crate", "src")
        files = {"lib.rs": lib, "plain.rs": "pub fn plain() {}\n", "one_tests.rs": TESTS, "two_tests.rs": TESTS, **(extra or {})}
        # A case about the package gives the list its manifest excludes
        # (`excluded`) or the manifest's whole text (`cargo`).
        if excluded is not None:
            cargo = manifest(excluded)
        if cargo is not None:
            files["../Cargo.toml"] = cargo
        for name, text in files.items():
            path = os.path.normpath(os.path.join(self.src, name))
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w", encoding="utf-8") as handle:
                handle.write(text)
        os.makedirs(os.path.join(self.home.name, "ci"))
        self.list = os.path.join(self.home.name, "ci", "parts.json")
        listing = {
            "package": "fixture",
            "source": "crate/src",
            "split_feature": "unit-split",
            "part_feature_prefix": "unit-part-",
            "parts": 2,
            "shared_min_users": 12,
            "ungated_lines_budget": budget,
            "modules": modules or {"1": ["one_tests"], "2": ["two_tests"]},
        }
        if cargo is not None:
            listing["package_manifest"] = "crate/Cargo.toml"
            listing["packaged_test_files"] = stated or []
        with open(self.list, "w", encoding="utf-8") as handle:
            json.dump(listing, handle)

    def run(self, *argv):
        """Run the tool; return (exit code, output)."""
        self.tool.ROOT = self.home.name
        self.tool.LIST = self.list
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            try:
                code = self.tool.main(["unit-test-parts.py", *argv])
            except SystemExit as stop:
                code = 1
                out.write(str(stop))
        return code, out.getvalue()

    def text(self, name):
        with open(os.path.join(self.src, name), encoding="utf-8") as handle:
            return handle.read()

    def modules(self):
        with open(self.list, encoding="utf-8") as handle:
            return json.load(handle)["modules"]

    def close(self):
        self.home.cleanup()


def main():
    tool = load()
    failures = []
    cases = []

    def hold(name, ok, said):
        cases.append(name)
        if not ok:
            failures.append(f"{name}: {said.strip()[-600:]}")

    def checked(lib, **crate):
        fixture = Crate(tool, lib, **crate)
        try:
            return fixture.run("check")
        finally:
            fixture.close()

    def accepted(name, lib, says=(), **crate):
        code, said = checked(lib, **crate)
        hold(name, code == 0 and "unit-test-parts: ok" in said and all(text in said for text in says), f"check must accept it and say {list(says)}, exit {code}: {said}")

    def refused(name, lib, says, **crate):
        code, said = checked(lib, **crate)
        hold(name, code == 1 and says in said, f"check must refuse it with `{says}`, exit {code}: {said}")

    lines = LIB.count("\n")

    # The fixture and what check accepts beside a part attribute.
    accepted("the fixture", LIB, says=["every part: 0 modules, 0 lines, 0 tests"])
    accepted("a comment that names a part feature", LIB + '// built with feature = "unit-part-2" in CI\n')
    accepted(
        "the lint attribute with trailing commas",
        LIB.replace('feature = "unit-part-2"\n', 'feature = "unit-part-2",\n').replace("allow(unused_imports, dead_code)\n", "allow(unused_imports, dead_code),\n"),
    )

    # A test module is read whatever stands above its `mod` line.
    third = {"extra": {"three_tests.rs": TESTS}}
    accepted(
        "an ungated test module under an attribute over several lines is counted",
        LIB + f"\n#[cfg(test)]\n{SEVERAL_LINES}mod three_tests;\n",
        says=["every part: 1 modules, 3 lines, 1 tests"],
        **third,
    )
    accepted(
        "a gated test module under an attribute over several lines is read with its part",
        LIB + f"\n#[cfg(test)]\n{GATE}\n{SEVERAL_LINES}mod three_tests;\n",
        says=["part 2: 2 modules, 6 lines, 2 tests"],
        modules={"1": ["one_tests"], "2": ["three_tests", "two_tests"]},
        **third,
    )
    accepted(
        "comments and blank lines between the test attribute and mod",
        LIB + "\n#[cfg(test)]\n// The rows of the third thing.\n/// Its documentation.\n\nmod three_tests;\n",
        says=["every part: 1 modules, 3 lines, 1 tests"],
        **third,
    )
    accepted(
        "a test attribute that says more than test",
        LIB + "\n#[cfg(all(test, unix))]\nmod three_tests;\n",
        says=["every part: 1 modules, 3 lines, 1 tests"],
        **third,
    )
    inner = "    mod inner_tests {\n        #[test]\n        fn runs() {}\n    }\n}\n"
    accepted(
        "a gated test module inside an inline module is listed by its whole path",
        LIB + f"\nmod wrapper {{\n    #[cfg(test)]\n    {GATE}\n{inner}",
        modules={"1": ["one_tests"], "2": ["two_tests", "wrapper::inner_tests"]},
    )
    accepted(
        "a module that also compiles outside tests is no test module: the test module inside it is the unit",
        LIB + f'\n#[cfg(any(test, feature = "extra"))]\nmod wrapper {{\n    #[cfg(test)]\n    {GATE}\n{inner}',
        modules={"1": ["one_tests"], "2": ["two_tests", "wrapper::inner_tests"]},
    )
    accepted(
        "a file declared inside an inline module of a test module is counted with it",
        LIB + "\n#[cfg(test)]\nmod outer_tests {\n    mod inner {\n        mod deep;\n    }\n}\n",
        says=["every part: 1 modules, 9 lines, 1 tests"],
        extra={"outer_tests/inner/deep.rs": TESTS},
    )
    accepted(
        "a test under an attribute over several lines is counted",
        LIB + "\n#[cfg(test)]\nmod three_tests;\n",
        says=["every part: 1 modules, 5 lines, 1 tests"],
        extra={"three_tests.rs": '#[tokio::test(\n    flavor = "multi_thread"\n)]\nasync fn runs() {}\n'},
    )
    support = {"extra": {"support.rs": "pub fn helper() {}\n"}}
    accepted(
        "a test module that holds no test is counted in every part",
        LIB + "\n#[cfg(test)]\nmod support;\n",
        says=["every part: 0 modules, 0 lines, 0 tests, and 1 support modules without tests, 2 lines: 2 lines"],
        **support,
    )
    refused(
        "the budget counts the test modules that hold no test",
        LIB + "\n#[cfg(test)]\nmod support;\n",
        "hold 2 lines, over the budget of 1",
        budget=1,
        **support,
    )
    accepted(
        "a bin target's test module is no module of the library",
        LIB,
        says=["every part: 0 modules, 0 lines, 0 tests"],
        extra={"bin/tool.rs": "fn main() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn runs() {}\n}\n"},
    )

    # A module the tool cannot read stops it.
    unread = "declares a module this tool does not read"
    refused(
        "a test module declared inside a macro",
        LIB + "\nmacro_rules! declare {\n    () => {\n        #[cfg(test)]\n        mod made_tests {\n            #[test]\n            fn runs() {}\n        }\n    };\n}\ndeclare!();\n",
        f"lib.rs:{lines + 5} {unread}: it stands inside a macro",
    )
    refused(
        "a module whose name a macro supplies",
        LIB + "\nmacro_rules! declare {\n    ($name:ident) => {\n        mod $name {}\n    };\n}\n",
        f"lib.rs:{lines + 4} {unread}: its name is not written out",
    )
    refused(
        "a test module declared inside a function",
        LIB + "\nfn holder() {\n    #[cfg(test)]\n    mod inner_tests {}\n}\n",
        f"lib.rs:{lines + 4} {unread}: it stands inside a block",
    )
    refused(
        "an ungated test module that resolves to no file",
        LIB + "\n#[cfg(test)]\nmod no_such_file_tests;\n",
        f"lib.rs:{lines + 3} `mod no_such_file_tests;` resolves to no file",
    )
    refused(
        "a gated test module that resolves to no file",
        LIB + f"\n#[cfg(test)]\n{GATE}\nmod no_such_file_tests;\n",
        f"lib.rs:{lines + 4} `mod no_such_file_tests;` resolves to no file",
    )
    refused(
        "a source file no mod reaches",
        LIB,
        "stray_tests.rs is a source file no `mod` of the library or of a bin target reaches",
        extra={"stray_tests.rs": TESTS},
    )
    refused(
        "a file two mods load",
        LIB + '\n#[cfg(test)]\n#[path = "one_tests.rs"]\nmod again_tests;\n',
        "one_tests.rs is loaded by a second `mod`",
    )
    refused(
        "a module made test-only by an inner attribute",
        LIB + "\nmod inner_only;\n",
        "inner_only.rs:1 is an inner cfg attribute",
        extra={"inner_only.rs": "#![cfg(test)]\n\n#[test]\nfn runs() {}\n"},
    )
    refused(
        "a module that takes its cfg from a cfg_attr",
        LIB + '\n#[cfg_attr(feature = "extra", cfg(test))]\nmod three_tests;\n',
        f"lib.rs:{lines + 3} takes a cfg or a path from a `cfg_attr`",
        **third,
    )
    refused(
        "an inline module with a path attribute",
        LIB + '\n#[path = "elsewhere"]\nmod moved {}\n',
        f"lib.rs:{lines + 3} is an inline module with a `#[path]`",
    )
    refused(
        "a test attribute that shares its line with the module",
        LIB + "\n#[cfg(test)] mod three_tests;\n",
        f"lib.rs:{lines + 2} is a test attribute that shares a line with other code",
        **third,
    )

    # A part attribute the tool cannot read as the gate of a test module.
    refused("a part attribute on a function", LIB + f"\n#[cfg(test)]\n{GATE}\nfn stray() {{}}\n", f"lib.rs:{lines + 3} {REFUSAL}")
    refused("a part attribute on a module that is no test module", LIB + f"\n{GATE}\nmod three_tests;\n", f"lib.rs:{lines + 2} carries a part attribute", **third)
    refused(
        "a part attribute in a bin target",
        LIB,
        "is not a module of the library",
        extra={"bin/tool.rs": f"fn main() {{}}\n\n#[cfg(test)]\n{GATE}\nmod tests {{\n    #[test]\n    fn runs() {{}}\n}}\n"},
    )
    refused("another cfg that names the split feature", LIB + '\n#[cfg(feature = "unit-split")]\nconst STRAY: u8 = 0;\n', f"lib.rs:{lines + 2} {REFUSAL}")
    refused("a lint attribute that leaves a part out", LIB.replace('            feature = "unit-part-1",\n', ""), f"lib.rs:3 {REFUSAL}")

    # apply: the gate under the test attribute, whatever follows it; then it rests.
    fixture = Crate(tool, LIB + f"\n#[cfg(test)]\n{SEVERAL_LINES}mod three_tests;\n", budget=1, **third)
    written = '\n#[cfg(test)]\n#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]\n' + SEVERAL_LINES + "mod three_tests;\n"
    applied, said = fixture.run("apply")
    gated = fixture.text("lib.rs").endswith(written) and fixture.modules() == {"1": ["one_tests", "three_tests"], "2": ["two_tests"]}
    rechecked, check_said = fixture.run("check")
    planned, plan_said = fixture.run("plan")
    hold(
        "apply gates a module under an attribute over several lines, check accepts it and apply rests",
        applied == 0 and gated and rechecked == 0 and "unit-test-parts: ok" in check_said
        and planned == 0 and "apply would rewrite 0 gate line(s); list unchanged" in plan_said,
        f"apply must write the part attribute under the test attribute and list the module, exit {applied}: {said}\n"
        f"{fixture.text('lib.rs')}\n{fixture.modules()}\ncheck, exit {rechecked}: {check_said}\nplan, exit {planned}: {plan_said}",
    )
    fixture.close()

    # apply: a gate inside a test module goes; the outer module is the unit.
    outer = LIB + "\n#[cfg(test)]\nmod outer_tests;\n"
    inside = f"#[cfg(test)]\n{GATE}\nmod inner {{\n    #[test]\n    fn runs() {{}}\n}}\n"
    refused("a gate inside a test module", outer, "gates a module inside another test module", extra={"outer_tests.rs": inside})
    fixture = Crate(tool, outer, extra={"outer_tests.rs": inside})
    applied, said = fixture.run("apply")
    removed = fixture.text("outer_tests.rs") == inside.replace(f"{GATE}\n", "")
    rechecked, check_said = fixture.run("check")
    hold(
        "apply removes a gate inside a test module and the outer module is the unit",
        applied == 0 and removed and rechecked == 0 and "every part: 1 modules, 6 lines, 1 tests" in check_said,
        f"apply, exit {applied}: {said}\n{fixture.text('outer_tests.rs')}\ncheck, exit {rechecked}: {check_said}",
    )
    fixture.close()

    # plan and apply write nothing over source the tool cannot read.
    blocked = LIB + f"\n#[cfg(test)]\n{SEVERAL_LINES}mod three_tests;\n\nfn holder() {{\n    #[cfg(test)]\n    mod inner_tests {{}}\n}}\n"
    for mode in ("plan", "apply"):
        fixture = Crate(tool, blocked, budget=1, **third)
        before = fixture.modules()
        code, said = fixture.run(mode)
        hold(
            f"{mode} stops on a module the tool cannot read",
            code == 1 and unread in said and fixture.text("lib.rs") == blocked and fixture.modules() == before,
            f"exit {code}: {said}",
        )
        fixture.close()

    # The package holds no test module file: only a test build reads one.
    both = ["/src/one_tests.rs", "/src/two_tests.rs"]
    held = "and the package holds it"
    accepted(
        "the package leaves every test module file out",
        LIB,
        says=["package: 2 test module files, 2 left out by `[package] exclude`, 0 held by a stated reason"],
        excluded=both,
    )
    refused(
        "a test module file the package holds",
        LIB,
        f"/src/two_tests.rs is a file of the test module lib.rs:two_tests {held}",
        excluded=["/src/one_tests.rs"],
    )
    refused(
        "a file declared inside a test module is a test module file",
        LIB + "\n#[cfg(test)]\nmod outer_tests {\n    mod inner {\n        mod deep;\n    }\n}\n",
        f"/src/outer_tests/inner/deep.rs is a file of the test module lib.rs:outer_tests {held}",
        extra={"outer_tests/inner/deep.rs": TESTS},
        excluded=both,
    )
    refused(
        "a test module file behind a feature is left out like any other",
        LIB + '\n#[cfg(all(test, feature = "extra"))]\nmod three_tests;\n',
        f"/src/three_tests.rs is a file of the test module lib.rs:three_tests {held}",
        excluded=both,
        **third,
    )
    accepted(
        "a directory the package leaves out covers the test module files under it",
        LIB + '\n#[cfg(test)]\n#[path = "../tests/support/helper.rs"]\nmod helper;\n',
        says=["package: 3 test module files, 3 left out by `[package] exclude`"],
        extra={"../tests/support/helper.rs": "pub fn helper() {}\n"},
        excluded=["/tests/", *both],
    )
    refused(
        "an excluded file that a build of the package reads",
        LIB,
        "names /src/plain.rs, which is no file of a test module: a build of the package would not find it",
        excluded=["/src/one_tests.rs", "/src/plain.rs", "/src/two_tests.rs"],
    )
    refused("an excluded path that does not exist", LIB, "names /src/gone_tests.rs, which does not exist", excluded=["/src/gone_tests.rs", *both])
    reason = [{"path": "/src/two_tests.rs", "reason": "the fixture's reason"}]
    accepted(
        "a stated reason keeps a test module file in the package",
        LIB,
        says=["package: 2 test module files, 1 left out by `[package] exclude`, 1 held by a stated reason"],
        excluded=["/src/one_tests.rs"],
        stated=reason,
    )
    refused(
        "a stated file without a reason",
        LIB,
        "an entry names a `path` and the `reason` the package needs that file",
        excluded=["/src/one_tests.rs"],
        stated=[{"path": "/src/two_tests.rs", "reason": " "}],
    )
    refused(
        "a stated file the package also leaves out",
        LIB,
        "/src/two_tests.rs is in `packaged_test_files` and in crate/Cargo.toml `[package] exclude`",
        excluded=both,
        stated=reason,
    )
    refused(
        "a stated file that is no test module file",
        LIB,
        "`packaged_test_files` names /src/plain.rs, which is no file of a test module",
        excluded=both,
        stated=[{"path": "/src/plain.rs", "reason": "the fixture's reason"}],
    )
    include = 'pub const ROWS: &str = include_str!("one_tests.rs");\n'
    refused(
        "an include of a test module file from code outside every test module",
        LIB + "\n" + include,
        f"lib.rs:{lines + 2} includes /src/one_tests.rs, a test module file, from code outside every test module",
        excluded=both,
    )
    accepted("an include of a test module file from a test module", LIB, extra={"two_tests.rs": TESTS + include}, excluded=both)
    refused(
        "a bin target that loads a test module file of the library",
        LIB,
        "bin/tool.rs:2 loads /src/one_tests.rs, a test module file of the library, as a module of a bin target",
        extra={"bin/tool.rs": '#[path = "../one_tests.rs"]\nmod rows;\n\nfn main() {}\n'},
        excluded=both,
    )
    refused(
        "an exclude entry that is no whole path",
        LIB,
        "holds '/src/*_tests.rs': this tool reads a whole path from the crate root",
        excluded=["/src/*_tests.rs"],
    )
    refused(
        "an exclude list on one line",
        LIB,
        "`[package] exclude` is not a list this tool reads",
        cargo=MANIFEST.replace("exclude = [\nEXCLUDED]", 'exclude = ["/src/one_tests.rs", "/src/two_tests.rs"]'),
    )

    # apply: the missing lines in order, after what the tool does not judge;
    # a file a build of the package reads leaves the list.
    fixture = Crate(tool, LIB + "\n#[cfg(test)]\nmod three_tests;\n", excluded=["/tests/", "/src/plain.rs", "/src/two_tests.rs"], **third)
    applied, said = fixture.run("apply")
    rewritten = fixture.text("../Cargo.toml") == manifest(["/tests/", "/src/one_tests.rs", "/src/three_tests.rs", "/src/two_tests.rs"])
    rechecked, check_said = fixture.run("check")
    planned, plan_said = fixture.run("plan")
    hold(
        "apply writes the package's exclude list, check accepts it and apply rests",
        applied == 0 and "package exclude rewritten" in said and rewritten and rechecked == 0 and "unit-test-parts: ok" in check_said
        and planned == 0 and "package exclude unchanged" in plan_said,
        f"apply, exit {applied}: {said}\n{fixture.text('../Cargo.toml')}\ncheck, exit {rechecked}: {check_said}\nplan, exit {planned}: {plan_said}",
    )
    # A rewritten manifest is a changed input of the Bazel module lock, which
    # records every workspace manifest by its digest: apply says so, and says
    # nothing of it while the manifest rests.
    hold(
        "apply says that a rewritten manifest needs the module lock refreshed, and nothing of it at rest",
        "make buildbuddy-lock-update" in said and "MODULE.bazel.lock" in said and "MODULE.bazel.lock" not in plan_said,
        f"apply, exit {applied}: {said}\nplan, exit {planned}: {plan_said}",
    )
    fixture.close()

    for failure in failures:
        sys.stderr.write(f"unit-test-parts-selftest: {failure}\n")
    if failures:
        sys.stderr.write(f"unit-test-parts-selftest: {len(failures)} of {len(cases)} cases fail\n")
        return 1
    print(f"unit-test-parts-selftest: {len(cases)} cases hold")
    return 0


if __name__ == "__main__":
    sys.exit(main())
