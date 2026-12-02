#!/usr/bin/env python3
"""The SDK generator refuses a generated module that declares a name twice.

A tagged union's variant type is named `<Union><Variant>`. A schema type of
that same name once made the generator emit the identifier twice: the
TypeScript did not compile and the Python silently shadowed the variant's
class, while the freshness check passed. These rows hold the guard that
now refuses such a module: each fails when the guard is removed.
"""

from __future__ import annotations

import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

GENERATOR = Path(__file__).resolve().parent.parent / "tools/sdk-codegen/generate.py"
SPEC = importlib.util.spec_from_file_location("sdk_codegen_duplicate_names", GENERATOR)
assert SPEC and SPEC.loader
codegen = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = codegen
SPEC.loader.exec_module(codegen)

# The two declarations as the generator emitted them for a union
# `StartPass` with a variant `not_run` beside a schema type `StartPassNotRun`.
PYTHON_COLLISION = '''\
from typing import Literal, Required, TypedDict

# Where a pass stands. The tag `pass` says which answer it is.
class StartPassNotRun(TypedDict, total=False):
    pass_: Required[Literal['not_run']]
    reason: Required["StartPassNotRun"]

class StartPassComplete(TypedDict, total=False):
    pass_: Required[Literal['complete']]

StartPass = StartPassNotRun | StartPassComplete

# Why no pass has run.
StartPassNotRun = Literal['no_pass_began', 'host_does_not_act']
'''

TYPESCRIPT_COLLISION = '''\
// Where a pass stands. The tag `pass` says which answer it is.
export interface StartPassNotRun {
  pass: "not_run";
  reason: StartPassNotRun;
}

export interface StartPassComplete {
  pass: "complete";
}

export type StartPass = StartPassNotRun | StartPassComplete;

// Why no pass has run.
export type StartPassNotRun = "no_pass_began" | "host_does_not_act";
'''


class DuplicateGeneratedNames(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.out = Path(self.temp.name)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def refused(self, name: str, content: str) -> str:
        path = self.out / name
        with self.assertRaises(codegen.GeneratedNameCollision) as raised:
            codegen._write_generated(path, content)
        self.assertFalse(path.exists(), f"{name} was written all the same")
        return str(raised.exception)

    def written(self, name: str, content: str) -> None:
        path = self.out / name
        codegen._write_generated(path, content)
        self.assertEqual(path.read_text(), content)

    def test_python_module_binding_a_name_twice_is_refused_naming_both(self) -> None:
        message = self.refused("types.py", PYTHON_COLLISION)
        self.assertIn("top-level name `StartPassNotRun` 2 times", message)
        self.assertIn("line 4: class StartPassNotRun(TypedDict, total=False):", message)
        self.assertIn(
            "line 14: StartPassNotRun = Literal['no_pass_began', 'host_does_not_act']",
            message,
        )
        # Each declaration is named with the schema description it came from.
        self.assertIn("declared under: Where a pass stands.", message)
        self.assertIn("declared under: Why no pass has run.", message)
        self.assertNotIn("StartPassComplete", message)

    def test_typescript_module_exporting_a_type_twice_is_refused_naming_both(self) -> None:
        message = self.refused("types.ts", TYPESCRIPT_COLLISION)
        self.assertIn("exported type `StartPassNotRun` 2 times", message)
        self.assertIn("line 2: export interface StartPassNotRun {", message)
        self.assertIn(
            'line 14: export type StartPassNotRun = "no_pass_began" | "host_does_not_act";',
            message,
        )
        self.assertIn("declared under: Where a pass stands.", message)
        self.assertIn("declared under: Why no pass has run.", message)

    def test_typescript_module_exporting_a_value_twice_is_refused(self) -> None:
        message = self.refused(
            "contracts.ts",
            'export const KIND = "a";\nexport function parse(): void {}\nexport const KIND = "b";\n',
        )
        self.assertIn("exported value `KIND` 2 times", message)

    def test_python_import_shadowed_by_a_declaration_is_refused(self) -> None:
        message = self.refused(
            "types.py", "from typing import Any\n\nclass Any:\n    pass\n"
        )
        self.assertIn("top-level name `Any` 2 times", message)

    def test_one_name_in_the_type_space_and_the_value_space_is_legal(self) -> None:
        # A constant and the type of its values share a name by design, and
        # an overloaded function declares its name once.
        self.written(
            "contracts.ts",
            "export const Mode = { A: \"a\" } as const;\n"
            "export type Mode = (typeof Mode)[keyof typeof Mode];\n"
            "export function parse(value: string): Mode;\n"
            "export function parse(value: number): Mode;\n"
            "export function parse(value: unknown): Mode {\n"
            "  return value as Mode;\n"
            "}\n",
        )

    def test_modules_without_a_repeated_name_are_written_as_they_are(self) -> None:
        self.written(
            "types.py",
            PYTHON_COLLISION.replace(
                "StartPassNotRun = Literal", "StartPassNotRunReason = Literal"
            ).replace('Required["StartPassNotRun"]', 'Required["StartPassNotRunReason"]'),
        )
        self.written(
            "types.ts",
            TYPESCRIPT_COLLISION.replace(
                "export type StartPassNotRun =", "export type StartPassNotRunReason ="
            ).replace("reason: StartPassNotRun;", "reason: StartPassNotRunReason;"),
        )

    def test_every_generated_module_is_written_through_the_guard(self) -> None:
        # A generated .py or .ts module written past the guard would not be
        # checked: the generator has no other write of one.
        source = GENERATOR.read_text()
        self.assertNotRegex(source, r'"[\w.]+\.(?:py|ts)"\)\.write_text\(')
        self.assertGreaterEqual(source.count("_write_generated(output_dir / "), 19)


if __name__ == "__main__":
    unittest.main()
