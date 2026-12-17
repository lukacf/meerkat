"""Exercise failures of the release check using the checked-in owner."""
from __future__ import annotations

import runpy
import unittest
from pathlib import Path

tool = runpy.run_path(str(Path(__file__).with_name("approval-contract.py")))
ROOT = tool["ROOT"]
SOURCE = (ROOT / tool["SOURCE"]).read_text()
project = tool["project"]
verify_usage = tool["verify_usage"]


class ApprovalContract(unittest.TestCase):
    def test_fresh_and_in_use(self) -> None:
        for name, body in project(SOURCE).items():
            self.assertEqual((ROOT / name).read_text(), body, name)
        for sdk, extension in [(tool["PYTHON"], "py"), (tool["TYPESCRIPT"], "ts")]:
            runtime = (ROOT / sdk / f"runtime.{extension}").read_text()
            verify_usage(SOURCE, sdk, runtime)
            for changed in [
                runtime.replace("GatingMethod.", "OldMethod."),
                runtime + '\nclient._rpc("meta/gating/bypass")',
            ]:
                with self.subTest(sdk=sdk), self.assertRaises(ValueError):
                    verify_usage(SOURCE, sdk, changed)

    def test_changed_wire_value_changes_both_projections(self) -> None:
        current = project(SOURCE)
        for original, changed in [
            ('"meta/gating/decide"', '"meta/gating/new_decide"'),
            ('("approve", GatingDecision::Approve)', '("accept", GatingDecision::Approve)'),
        ]:
            candidate = project(SOURCE.replace(original, changed))
            for name, body in current.items():
                with self.subTest(original=original, name=name):
                    self.assertNotEqual(body, candidate[name])

    def test_incomplete_or_ambiguous_tables_fail(self) -> None:
        for corrupt in [
            SOURCE.replace('"meta/gating/withdraw"', '"meta/gating/decide"'),
            SOURCE.replace('("approve", GatingDecision::Approve)', '("reject", GatingDecision::Approve)'),
            SOURCE.replace("Alerts ALERTS =", "Questions ALERTS ="),
            SOURCE.replace("Alerts ALERTS =", "Alerts QUESTIONS ="),
            SOURCE.replace("Decide DECIDE =", "Decide DECIDE :"),
            SOURCE.replace("operations! {", "missing! {"),
            SOURCE.replace("pub(crate) const DECISIONS:", "const OLD:"),
            SOURCE + "\noperations! {\n}\n",
        ]:
            with self.assertRaises(ValueError):
                project(corrupt)

    def test_new_host_method_needs_sdk_registration(self) -> None:
        expanded = SOURCE.replace(
            "operations! {", 'operations! {\n    Another ANOTHER = "meta/gating/another",'
        )
        for sdk, extension in [(tool["PYTHON"], "py"), (tool["TYPESCRIPT"], "ts")]:
            runtime = (ROOT / sdk / f"runtime.{extension}").read_text()
            with self.assertRaisesRegex(ValueError, "meta/gating/another"):
                verify_usage(expanded, sdk, runtime)


if __name__ == "__main__":
    unittest.main()
