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
    manifest's `[package] exclude` does not cover (declared on its own line,
    inside a test module, or behind a feature), an excluded file that a
    build of the package reads, and an include of a test module file from
    code outside every test module; apply writes the missing lines in order;
    a stated reason keeps a file in the package;
  - reads the exclude list as Cargo does, in the forms it can answer for: a
    whole path, a name at any depth under a directory (`/src/**/*_tests.rs`,
    `/src/**/tests/`) and `!` before a whole file path. It refuses every
    other form, a source a build reads that a name matches (rename it or
    list it), a `!` entry that keeps nothing or keeps a test module file
    without a stated reason, and an include of any file the list leaves
    out; apply keeps the names and drops the lines they cover.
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
    allow(unused_imports, dead_code, clippy::items_after_test_module)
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
        LIB.replace('feature = "unit-part-2"\n', 'feature = "unit-part-2",\n').replace("items_after_test_module)\n", "items_after_test_module),\n"),
    )

    # The voice harness has no ownership of its own. The same dependency
    # closure has to be visible from both the numbered and the voice build.
    name = "two_tests::exercises_console_voice"
    nested = "two_tests::gateway_openai_live_registration::runs"
    helper = "\n#[cfg(test)]\n" + GATE + "\nmod helper_tests;\n"
    fixture = Crate(tool, LIB + helper, extra={
        "two_tests.rs": "#[test]\nfn exercises_console_voice() { super::helper_tests::help(); }\n",
        "helper_tests.rs": "pub fn help() {}\n",
    }, modules={"1": ["one_tests"], "2": ["helper_tests", "two_tests"]})
    try:
        code, said = fixture.run("check")
        hold("a new matching function needs a voice gate", code == 1 and "wrong unit-voice gate" in said, said)
        code, said = fixture.run("apply")
        hold("apply includes the helper", code == 0 and fixture.text("lib.rs").count('feature = "unit-voice"') == 2, said)
        code, said = fixture.run("check")
        hold("voice gates are valid", code == 0, said)
        code, said = fixture.run("plan")
        hold("multi-line voice gates are stable", code == 0 and "rewrite 0 gate" in said, said)

        def write(path, body):
            target = os.path.join(fixture.home.name, path)
            os.makedirs(os.path.dirname(target), exist_ok=True)
            with open(target, "w", encoding="utf-8") as handle:
                handle.write(body)
            return target

        def listing(path, names, ignored=False):
            testcases = {n: {"filter-match": {"status": "matches"}} for n in names}
            if ignored is not None:
                for case in testcases.values():
                    case["ignored"] = ignored
            return write(path, json.dumps({"rust-suites": {"meerkat-meta": {"status": "listed", "testcases": testcases}}}))

        shared = "console_voice_common"
        one, two = listing("one.json", [shared]), listing("two.json", [name])
        def record(lane, names):
            with open(fixture.list, encoding="utf-8") as handle:
                digest = tool.exclusions(tool.Tree(json.load(handle)), lane)
            write(f"scripts/unit-{lane}-tests.json", json.dumps({"matches": names, "excluded_sha256": digest}))

        record("voice", [shared, name])
        code, inventory = fixture.run("voice-inventory", one, two)
        hold("numbered union", code == 0 and json.loads(inventory)["matches"] == [shared, name], inventory)
        for part, current in (("1", one), ("2", two)):
            code, said = fixture.run("voice-verify", current, part)
            hold(f"voice refresh part {part} agrees", code == 0, said)
        generated = "one_tests::console_voice_new"
        stale = listing("fresh.json", [shared, generated])
        code, said = fixture.run("voice-verify", stale, "1")
        hold("voice refresh catches a generated case absent from stale evidence", code == 1 and generated in said, said)
        code, said = fixture.run("voice-verify", two, "1")
        hold("voice refresh refuses another part's list", code == 1 and shared in said, said)
        code, said = fixture.run("voice-verify", one, "0")
        hold("voice refresh rejects invalid part", code == 1 and "invalid unit part" in said, said)
        code, said = fixture.run("voice-eligible")
        hold("numbered evidence enables voice", code == 0, said)
        code, said = fixture.run("voice-verify", listing("both.json", [name, shared]))
        hold("voice covers both parts", code == 0, said)
        for label, ignored in (("ignored", True), ("missing", None), ("number", 0)):
            changed = listing("changed.json", [name, shared], ignored)
            code, said = fixture.run("voice-verify", changed)
            hold(f"{label} ignore flag refused in smaller voice build", code == 1 and "ignored" in said, said)
            numbered = listing("part.json", [name], ignored)
            code, said = fixture.run("voice-inventory", one, numbered)
            hold(f"{label} ignore flag refused in numbered voice build", code == 1 and "ignored" in said, said)
        def with_ignored(names, ignored_name):
            data = {"name": "meerkat-meta", "status": "listed", "testcases": {
                n: {"filter-match": {"status": "matches"}, "ignored": False} for n in names}}
            data["testcases"][ignored_name] = {
                "filter-match": {"status": "mismatch", "reason": "ignored"}, "ignored": True}
            return write("real-ignored.json", json.dumps({"rust-suites": {"meerkat-meta": data}}))

        probe = tool.LIVE_VOICE_PROBE
        code, said = fixture.run("voice-verify", with_ignored([name, shared], probe))
        hold("billed voice probe stays outside CI", code == 0, said)
        code, said = fixture.run("voice-verify", listing("billable.json", [name, shared, probe]))
        hold("billed voice probe cannot become runnable", code == 1 and "must remain ignored" in said, said)
        code, said = fixture.run("voice-verify", with_ignored([name, shared], nested))
        hold("nextest ignoring a new voice case fails", code == 1 and "ignored" in said, said)
        code, said = fixture.run("voice-refresh", one, two)
        hold("refresh never takes archived lists", code == 1 and "takes no archived" in said, said)
        code, said = fixture.run("voice-verify", two)
        hold("missing shared case fails", code == 1 and shared in said, said)
        code, said = fixture.run("voice-verify", listing("extra.json", [name, shared, nested]))
        hold("new case needs evidence", code == 1 and nested in said, said)
        code, said = fixture.run("voice-inventory", two, one)
        hold("part filters must be honored", code == 1 and "does not belong" in said, said)
        write("crate/src/one_tests.rs", TESTS + "generate_tests!(new);\n")
        code, said = fixture.run("check")
        hold("unrelated changes preserve numbered ownership", code == 0, said)
        code, said = fixture.run("voice-eligible")
        hold("changed macro input requires numbered fallback", code == 1 and "exclusions changed" in said, said)
        code, stale = fixture.run("voice-inventory", one, two)
        hold("old lists cannot stamp a new voice digest", code == 1 and "voice-refresh" in stale, stale)
        generated = listing("generated.json", ["one_tests::console_voice_generated"])
        code, said = fixture.run("voice-inventory", generated, two)
        hold("a generated case must compile in the voice harness", code == 1 and "voice harness omits" in said, said)
        write("crate/src/two_tests.rs", "mod gateway_openai_live_registration {\n" + TESTS + "}\n")
        code, said = fixture.run("apply")
        hold("nested match keeps only the direct gate", code == 0 and fixture.text("lib.rs").count('feature = "unit-voice"') == 1, said)
        write("crate/src/two_tests.rs", TESTS)
        code, said = fixture.run("apply")
        hold("last match removed", code == 0 and "unit-voice" not in fixture.text("lib.rs"), said)
        # Both restricted builds can need the same numbered module and helper.
        write("crate/src/two_tests.rs", "#[test]\nfn extension_console_voice() { super::helper_tests::help(); }\n")
        code, said = fixture.run("apply")
        mixed = fixture.text("lib.rs")
        hold("both gates reach the helper", code == 0 and mixed.count('feature = "unit-extension"') == mixed.count('feature = "unit-voice"') == 2, said)
        code, said = fixture.run("check")
        hold("dual gates preserve ownership", code == 0, said)
        ext_name = "two_tests::extension_console_voice"
        ext_shared = "document_mcp_child_supply"
        first = listing("ext-one.json", [ext_shared])
        second = listing("ext-two.json", [ext_name])
        record("extension", [ext_shared, ext_name])
        code, evidence = fixture.run("extension-inventory", first, second)
        hold("extension inventory from numbered builds", code == 0 and json.loads(evidence)["matches"] == [ext_shared, ext_name], evidence)
        for part, current in (("1", first), ("2", second)):
            code, said = fixture.run("extension-verify", current, part)
            hold(f"extension refresh part {part} agrees", code == 0, said)
        generated = "one_tests::extension_new"
        stale = listing("fresh.json", [ext_shared, generated])
        code, said = fixture.run("extension-verify", stale, "1")
        hold("extension refresh catches a generated case absent from stale evidence", code == 1 and generated in said, said)
        code, said = fixture.run("extension-verify", second, "1")
        hold("extension refresh refuses another part's list", code == 1 and ext_shared in said, said)
        code, said = fixture.run("extension-verify", first, "0")
        hold("extension refresh rejects invalid part", code == 1 and "invalid unit part" in said, said)
        code, said = fixture.run("extension-eligible")
        hold("extension evidence enables the smaller build", code == 0, said)
        code, said = fixture.run("extension-verify", listing("all.json", [ext_name, ext_shared]))
        hold("extension exact selection", code == 0, said)
        for label, ignored in (("ignored", True), ("missing", None), ("number", 0)):
            changed = listing("changed.json", [ext_name, ext_shared], ignored)
            code, said = fixture.run("extension-verify", changed)
            hold(f"{label} ignore flag refused in smaller build", code == 1 and "ignored" in said, said)
            numbered = listing("part.json", [ext_name], ignored)
            code, said = fixture.run("extension-inventory", first, numbered)
            hold(f"{label} ignore flag refused in numbered build", code == 1 and "ignored" in said, said)
        code, said = fixture.run("extension-inventory", first, with_ignored([ext_name], "two_tests::extension_new"))
        hold("nextest ignoring a new extension case fails", code == 1 and "ignored" in said, said)
        extra = "two_tests::extension_new"
        code, said = fixture.run("extension-verify", listing("extra.json", [ext_shared, ext_name, extra]))
        hold("new case in a selected extension module needs evidence", code == 1 and extra in said, said)
        code, said = fixture.run("extension-verify", first)
        hold("missing extension test rejected", code == 1 and ext_name in said, said)
        code, said = fixture.run("extension-verify", listing("wrong.json", [name, ext_shared]))
        hold("unrelated voice test rejected", code == 1 and "only extension" in said, said)
        code, said = fixture.run("extension-inventory", second, first)
        hold("extension owner mismatch rejected", code == 1 and "does not belong" in said, said)
        write("crate/src/one_tests.rs", TESTS + "generate_tests!(changed);\n")
        code, said = fixture.run("extension-eligible")
        hold("changed omitted module disables extension shortcut", code == 1 and "exclusions changed" in said, said)
        generated = "one_tests::extension_new"
        fresh = listing("fresh.json", [ext_shared, generated])
        code, said = fixture.run("extension-inventory", fresh, second)
        hold("a generated case must compile in the extension harness", code == 1 and "extension harness omits" in said, said)
        code, stale = fixture.run("extension-inventory", first, second)
        hold("old lists cannot stamp a new digest", code == 1 and "extension-refresh" in stale, stale)
        # Even a hand-edited digest must still pass the fresh numbered job.
        record("extension", [ext_shared, ext_name])
        code, said = fixture.run("extension-verify", fresh, "1")
        hold("numbered refresh catches stale lists with a current digest", code == 1 and generated in said, said)
        write("crate/src/one_tests.rs", TESTS + "#[test]\nfn extension_new() {}\n")
        code, said = fixture.run("extension-eligible")
        hold("new literal case needs a new extension gate", code == 1 and "wrong unit-extension gate" in said, said)
    finally:
        fixture.close()

    refused("a stray extension gate", LIB + '#[cfg(feature = "unit-extension")]\nfn f() {}\n', REFUSAL)
    refused("a stray voice gate", LIB + '#[cfg(feature = "unit-voice")]\nfn f() {}\n', REFUSAL)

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

    # The exclude list names patterns: a name at any depth under a directory
    # covers a test module file as it stands, so a new one with a usual name
    # changes no manifest. The tool reads the forms it can answer for as
    # Cargo does, and stops on any other.
    names = ["/src/**/*_tests.rs"]
    accepted(
        "a name at any depth leaves the test module files out",
        LIB,
        says=["package: 2 test module files, 2 left out by `[package] exclude`, 0 held by a stated reason"],
        excluded=names,
    )
    refused(
        "a test module file that no name and no line covers",
        LIB + "\n#[cfg(test)]\nmod support;\n",
        f"/src/support.rs is a file of the test module lib.rs:support {held}",
        excluded=names,
        **support,
    )
    later = {"extra": {"later_tests.rs": "pub fn later() {}\n"}}
    leaves_out = "is no file of a test module and crate/Cargo.toml `[package] exclude` leaves it out (`/src/**/*_tests.rs`)"
    refused(
        "a source a build reads that a later change names like a test module file",
        LIB + "\npub mod later_tests;\n",
        f"/src/later_tests.rs {leaves_out}: a build of the package would not find it. Rename it, or list it in that exclude as `!/src/later_tests.rs`",
        excluded=names,
        **later,
    )
    accepted(
        "a source a build reads that is listed after the name that matches it",
        LIB + "\npub mod later_tests;\n",
        says=["package: 2 test module files, 2 left out by `[package] exclude`"],
        excluded=[*names, "!/src/later_tests.rs"],
        **later,
    )
    refused(
        "a source a build reads that is listed before the name that matches it",
        LIB + "\npub mod later_tests;\n",
        f"/src/later_tests.rs {leaves_out}",
        excluded=["!/src/later_tests.rs", *names],
        **later,
    )
    refused(
        "a `!` entry for a file that no name before it leaves out",
        LIB,
        "names !/src/plain.rs, which no name before it leaves out",
        excluded=[*names, "!/src/plain.rs"],
    )
    refused(
        "a `!` entry that puts a test module file back with no stated reason",
        LIB,
        f"/src/two_tests.rs is a file of the test module lib.rs:two_tests {held}",
        excluded=[*names, "!/src/two_tests.rs"],
    )
    accepted(
        "a stated reason keeps a test module file that a name matches, listed after it",
        LIB,
        says=["package: 2 test module files, 1 left out by `[package] exclude`, 1 held by a stated reason"],
        excluded=[*names, "!/src/two_tests.rs"],
        stated=reason,
    )
    refused(
        "a stated file that a name still leaves out",
        LIB,
        "/src/two_tests.rs is in `packaged_test_files` and in crate/Cargo.toml `[package] exclude` (`/src/**/*_tests.rs`)",
        excluded=names,
        stated=reason,
    )
    directories = [*names, "/src/**/tests/"]
    declares = "pub fn plain() {}\n\n#[cfg(test)]\nmod tests;\n"
    accepted(
        "a directory name at any depth covers the files under it",
        LIB,
        says=["package: 4 test module files, 4 left out by `[package] exclude`"],
        extra={"plain.rs": declares, "plain/tests/mod.rs": "mod inner;\n", "plain/tests/inner.rs": TESTS},
        excluded=directories,
    )
    refused(
        "a directory name covers no file of that name",
        LIB,
        f"/src/plain/tests.rs is a file of the test module plain.rs:tests {held}",
        extra={"plain.rs": declares, "plain/tests.rs": TESTS},
        excluded=directories,
    )
    refused(
        "a source a build reads in a directory the list leaves out",
        LIB + "\npub mod area;\n",
        "/src/area/tests/used.rs is no file of a test module and crate/Cargo.toml `[package] exclude` leaves its directory out (`/src/**/tests/`)",
        extra={"area.rs": '#[path = "area/tests/used.rs"]\npub mod used;\n', "area/tests/used.rs": "pub fn used() {}\n"},
        excluded=directories,
    )
    refused(
        "a `!` entry under a directory the list leaves out",
        LIB + "\npub mod area;\n",
        "names !/src/area/tests/used.rs under a directory it leaves out (`/src/**/tests/`)",
        extra={"area.rs": '#[path = "area/tests/used.rs"]\npub mod used;\n', "area/tests/used.rs": "pub fn used() {}\n"},
        excluded=[*directories, "!/src/area/tests/used.rs"],
    )
    refused(
        "an include, from code outside every test module, of a file the list leaves out",
        LIB + '\npub const TABLE: &str = include_str!("rows/tests/table.txt");\n',
        f"lib.rs:{lines + 2} includes /src/rows/tests/table.txt, which crate/Cargo.toml `[package] exclude` leaves out (`/src/**/tests/`)",
        extra={"rows/tests/table.txt": "rows\n"},
        excluded=directories,
    )
    refused(
        "a whole path that names a directory without its closing `/`",
        LIB,
        "names /src/rows, a directory: write it with a closing `/`",
        extra={"rows/table.txt": "rows\n"},
        excluded=[*both, "/src/rows"],
    )
    forms = "this tool reads a whole path from the crate root (a file, or a directory with a closing `/`), a name at any depth under a directory"
    for entry, what in (
        ("*_tests.rs", "a name that does not start at the crate root"),
        ("/src/**/rows/*_tests.rs", "a path after `**`"),
        ("!/src/**/*_tests.rs", "a `!` before a pattern"),
        ("/src/**/*_tests.r?", "a pattern character this tool does not read"),
    ):
        refused(f"an exclude entry in a form this tool does not read: {what}", LIB, f"holds {entry!r}: {forms}", excluded=[entry])

    # What the tool cannot answer for, it does not pass. Cargo drops white
    # space at the end of an entry: read with it, a name would match no
    # file here and a source a build reads in the package Cargo makes.
    review = {"extra": {"later_review.rs": "pub fn later() {}\n"}}
    for entry, what in (("/src/**/*_review.rs ", "at its end"), (" /src/**/*_review.rs", "at its start")):
        refused(
            f"an exclude entry with white space {what}",
            LIB + "\npub mod later_review;\n",
            f"holds {entry!r}: an entry begins and ends without white space",
            excluded=[*both, entry],
            **review,
        )
    # With `include` set, Cargo does not read `exclude` at all.
    refused(
        "a manifest that sets `[package] include`",
        LIB,
        "sets `[package] include`: Cargo then does not read `exclude`",
        cargo=manifest(both).replace("# What the package leaves out.\n", 'include = ["/src/"]\n# What the package leaves out.\n'),
    )
    # An include is read wherever it stands and however it is laid out, and
    # one whose path is not written out stops check where a build reads it.
    refused(
        "an include laid out over several lines, with the comma that closes its path",
        LIB + '\npub const ROWS: &str = include_str!(\n    "one_tests.rs",\n);\n',
        f"lib.rs:{lines + 2} includes /src/one_tests.rs, a test module file, from code outside every test module",
        excluded=both,
    )
    refused(
        "an include in an attribute",
        LIB + '\n#[doc = include_str!("one_tests.rs")]\npub fn documented() {}\n',
        f"lib.rs:{lines + 2} includes /src/one_tests.rs, a test module file, from code outside every test module",
        excluded=both,
    )
    built = 'pub const ROWS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/one_tests.rs"));\n'
    refused(
        "an include whose path is not one string written out, in code a build reads",
        LIB + "\n" + built,
        f"lib.rs:{lines + 2} includes a path that is not one string written out, from code outside every test module",
        excluded=both,
    )
    accepted("an include whose path is not one string written out, in a test module", LIB, extra={"two_tests.rs": TESTS + built}, excluded=both)

    # A bare `NAME::` names the module NAME of the scope it stands in. A file
    # that declares its own `tests` and calls `tests::probe()` does not name
    # the `tests` of the module above it, so it does not hold that one in
    # every part.
    area = LIB + "\npub mod area;\n"
    gated_area = f"pub mod inner;\n\n#[cfg(test)]\n{GATE}\nmod tests;\n"
    with_area = {"1": ["one_tests"], "2": ["area::tests", "two_tests"]}
    probe = "    pub fn probe() {}\n\n    #[test]\n    fn runs() {}\n"
    own = f"#[cfg(test)]\npub fn peek() {{\n    tests::probe();\n}}\n\n#[cfg(test)]\nmod tests {{\n{probe}}}\n"
    accepted(
        "a bare name in a file that declares its own module of that name does not name the one above",
        area,
        says=["part 2: 2 modules, 6 lines, 2 tests"],
        extra={"area.rs": gated_area, "area/tests.rs": TESTS, "area/inner.rs": own},
        modules=with_area,
    )
    wrapped = "mod wrap {\n" + "".join(f"    {line}\n" if line else "\n" for line in own.rstrip("\n").split("\n")) + "}\n"
    accepted(
        "a bare name in an inline module that declares its own module of that name does not name the one above",
        area,
        says=["part 2: 2 modules, 6 lines, 2 tests"],
        extra={"area.rs": gated_area, "area/tests.rs": TESTS, "area/inner.rs": wrapped},
        modules=with_area,
    )
    refused(
        "a bare name in the file that declares the module names it",
        area,
        "area.rs:tests (part 2) is named at area.rs:9, outside every test module: it must stay ungated",
        extra={"area.rs": gated_area + "\n#[cfg(test)]\npub fn peek() {\n    tests::probe();\n}\n", "area/tests.rs": "pub fn probe() {}\n\n" + TESTS, "area/inner.rs": "pub fn inner() {}\n"},
        modules=with_area,
    )
    refused(
        "a bare name in an inline module that declares no module of that name names the one above",
        area,
        "area.rs:tests (part 2) is named at area/inner.rs:4, outside every test module: it must stay ungated",
        extra={
            "area.rs": gated_area,
            "area/tests.rs": TESTS,
            "area/inner.rs": f"mod wrap {{\n    #[cfg(test)]\n    pub fn peek() {{\n        tests::probe();\n    }}\n}}\n\n#[cfg(test)]\nmod tests {{\n{probe}}}\n",
        },
        modules=with_area,
    )
    # A name inside the braces of a `use`, or on a later line of one, is no
    # bare name: it continues the path before it, so it names the module
    # that path leads to, whatever the file declares itself. Read as the
    # file's own, a part build without that module would not compile.
    calls_outer = f"#[cfg(test)]\npub fn peek() {{\n    outer_probe();\n}}\n\n#[cfg(test)]\nmod tests {{\n{probe}}}\n"
    for form, use, line in (
        ("on one line", "use super::{tests::probe as outer_probe};", 2),
        ("over several lines", "use super::{\n    tests::probe as outer_probe,\n};", 3),
        ("from the crate root", "use crate::area::{tests::probe as outer_probe};", 2),
        ("without braces, on the line after the path begins", "use super::\n    tests::probe as outer_probe;", 3),
    ):
        refused(
            f"a name that continues the path of a use, {form}, names the module the path leads to",
            area,
            f"area.rs:tests (part 2) is named at area/inner.rs:{line}, outside every test module: it must stay ungated",
            extra={"area.rs": gated_area, "area/tests.rs": "pub fn probe() {}\n\n" + TESTS, "area/inner.rs": f"#[cfg(test)]\n{use}\n\n{calls_outer}"},
            modules=with_area,
        )
    accepted(
        "a use that begins with the bare name, in a file that declares its own module of that name, names that one",
        area,
        says=["part 2: 2 modules, 6 lines, 2 tests"],
        extra={
            "area.rs": gated_area,
            "area/tests.rs": TESTS,
            "area/inner.rs": f"#[cfg(test)]\nuse tests::probe as own_probe;\n\n#[cfg(test)]\npub fn peek() {{\n    own_probe();\n}}\n\n#[cfg(test)]\nmod tests {{\n{probe}}}\n",
        },
        modules=with_area,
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

    # apply with names in the list: the names stay as written, a line a name
    # covers leaves, a test module file nothing covers gets its line, a
    # listed source a build reads stays listed after the names, and a `!`
    # entry for a test module file with no stated reason leaves.
    fixture = Crate(
        tool,
        LIB + "\npub mod later_tests;\n\n#[cfg(test)]\nmod support;\n",
        extra={"later_tests.rs": "pub fn later() {}\n", "support.rs": "pub fn helper() {}\n"},
        excluded=["/tests/", "!/src/later_tests.rs", "/src/**/*_tests.rs", "/src/one_tests.rs", "/src/plain.rs", "!/src/two_tests.rs"],
    )
    applied, said = fixture.run("apply")
    rewritten = fixture.text("../Cargo.toml") == manifest(["/tests/", "/src/**/*_tests.rs", "/src/support.rs", "!/src/later_tests.rs"])
    rechecked, check_said = fixture.run("check")
    planned, plan_said = fixture.run("plan")
    hold(
        "apply keeps the names, drops the lines they cover and lists what they do not, check accepts it and apply rests",
        applied == 0 and "package exclude rewritten" in said and rewritten and rechecked == 0 and "unit-test-parts: ok" in check_said
        and planned == 0 and "package exclude unchanged" in plan_said,
        f"apply, exit {applied}: {said}\n{fixture.text('../Cargo.toml')}\ncheck, exit {rechecked}: {check_said}\nplan, exit {planned}: {plan_said}",
    )
    fixture.close()

    # apply writes the `!` entry of a stated test module file that a name matches.
    fixture = Crate(tool, LIB, excluded=names, stated=reason)
    applied, said = fixture.run("apply")
    rewritten = fixture.text("../Cargo.toml") == manifest([*names, "!/src/two_tests.rs"])
    rechecked, check_said = fixture.run("check")
    hold(
        "apply lists a stated test module file after the name that matches it",
        applied == 0 and rewritten and rechecked == 0 and "1 left out by `[package] exclude`, 1 held by a stated reason" in check_said,
        f"apply, exit {applied}: {said}\n{fixture.text('../Cargo.toml')}\ncheck, exit {rechecked}: {check_said}",
    )
    fixture.close()

    # A module that both parts name stays in every part: to gate it, apply
    # would have to pull the modules of both parts into one. A module that
    # one part names joins that part.
    shared = LIB + "\n#[cfg(test)]\nmod shared_tests;\n"
    helper = "pub fn helper() {}\n\n#[test]\nfn runs() {}\n"
    calls = "use super::shared_tests::helper;\n\n#[test]\nfn runs() {\n    helper();\n}\n"
    fixture = Crate(tool, shared, extra={"shared_tests.rs": helper, "one_tests.rs": calls, "two_tests.rs": calls})
    before = fixture.modules()
    planned, plan_said = fixture.run("plan")
    applied, said = fixture.run("apply")
    rechecked, check_said = fixture.run("check")
    hold(
        "apply leaves a module that both parts name in every part and moves no module",
        planned == 0 and "apply would rewrite 0 gate line(s); list unchanged" in plan_said and applied == 0 and fixture.text("lib.rs") == shared
        and fixture.modules() == before and rechecked == 0 and "every part: 1 modules, 5 lines, 1 tests" in check_said,
        f"plan, exit {planned}: {plan_said}\napply, exit {applied}: {said}\n{fixture.text('lib.rs')}\ncheck, exit {rechecked}: {check_said}",
    )
    fixture.close()
    fixture = Crate(tool, shared, extra={"shared_tests.rs": helper, "one_tests.rs": calls})
    applied, said = fixture.run("apply")
    rechecked, check_said = fixture.run("check")
    hold(
        "apply gates a module that one part names to that part",
        applied == 0 and fixture.modules() == {"1": ["one_tests", "shared_tests"], "2": ["two_tests"]} and rechecked == 0
        and "part 1: 2 modules" in check_said,
        f"apply, exit {applied}: {said}\n{fixture.text('lib.rs')}\ncheck, exit {rechecked}: {check_said}",
    )
    fixture.close()

    # apply rests after one run. Where it has to move a module (a module of
    # part 2 names a gated module of part 1), a module it would have left in
    # every part because both parts named it is looked at again: after the
    # move one part names it, so it joins that part in the same run.
    both_call = "use super::given_tests::given;\nuse super::shared_tests::helper;\n\n#[test]\nfn runs() {\n    helper();\n    given();\n}\n"
    fixture = Crate(
        tool,
        shared + "\n#[cfg(test)]\n" + GATE.replace("unit-part-2", "unit-part-1") + "\nmod given_tests;\n",
        extra={"shared_tests.rs": helper, "given_tests.rs": "pub fn given() {}\n\n#[test]\nfn runs() {}\n", "one_tests.rs": both_call, "two_tests.rs": both_call},
        modules={"1": ["given_tests", "one_tests"], "2": ["two_tests"]},
    )
    applied, said = fixture.run("apply")
    planned, plan_said = fixture.run("plan")
    rechecked, check_said = fixture.run("check")
    hold(
        "apply rests after one run where it moves a module that named a module of every part",
        applied == 0 and fixture.modules() == {"1": ["given_tests", "one_tests", "shared_tests", "two_tests"], "2": []}
        and planned == 0 and "apply would rewrite 0 gate line(s); list unchanged" in plan_said and rechecked == 0,
        f"apply, exit {applied}: {said}\n{fixture.modules()}\nplan, exit {planned}: {plan_said}\ncheck, exit {rechecked}: {check_said}",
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
