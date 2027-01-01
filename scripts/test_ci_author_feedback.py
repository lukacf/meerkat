"""Offline controls for the advisory. Run with python3 -IB scripts/test_ci_author_feedback.py."""
import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("advice", Path(__file__).with_name("ci-author-feedback.py"))
advice = importlib.util.module_from_spec(spec)
spec.loader.exec_module(advice)


def enums(*names):
    return "".join(f"pub enum {kind} {{\n" + "".join(f"    {n},\n" for n in names) + "}\n"
                   for kind in ("InputKind", "EffectKind", "TransitionId"))


class Advice(unittest.TestCase):
    def test_insert_remove_and_documented_retirement(self):
        old = enums("A", "B")
        documented = enums("A", "B", "C").replace("    B,", "    /// Retired\n    B,")
        self.assertEqual(list(advice.positions("machine", old, documented)), [])
        for new in (enums("A", "C", "B"), enums("A")):
            warnings = list(advice.positions("machine", old, new))
            self.assertEqual(len(warnings), 3)
            self.assertTrue(all("B at 1" in warning for warning in warnings))

    def test_unknown_layout_cannot_look_clean(self):
        with self.assertRaises(ValueError):
            list(advice.positions("machine", enums("A"), enums("A = 42")))

    def test_deleted_diagnostic_still_emitted_elsewhere(self):
        sibling = advice.SIBLINGS + "case.rs"
        text = 'async fn required() {\n    assert!(detail.contains("retry later"));\n}\n'
        change = '-    return error("please retry later");\n+    return error("deferred");\n'
        with patch.object(advice, "git", side_effect=[change, sibling]), patch.object(advice, "read", return_value=text):
            warning, = advice.delivery_checks("base", "head")
            self.assertIn("case.rs required", warning)
        with patch.object(advice, "git", return_value='+    return error("please retry later");'):
            self.assertEqual(list(advice.delivery_checks("base", "head")), [])

    def test_preview_reads_inherited_constraints_even_without_new_edits(self):
        owner = 'let published_last = position("B");\nassert_eq!(published_last, 1, "pin");'
        state = "pub struct State {\n    pub phase: Phase,\n    pub count: usize,\n}\n"
        def inspect(preview, names, literal):
            runtime = f'fn mob_runtime_parity_field_value() {{\n    "{literal}"\n}}\n'
            files = {advice.OWNER: owner, advice.MOB: enums(*names) + state, advice.RUNTIME: runtime}
            with patch.object(advice, "git", return_value="other.rs"), patch.object(
                advice, "read", side_effect=lambda _, path: files[path]
            ):
                return [key for key, _ in advice.inspect("base", "head", preview)]
        self.assertEqual(inspect(False, "ACB", "other"), [])
        self.assertEqual(inspect(True, "ACB", "other"), ["ordering", "parity"])
        self.assertEqual(inspect(True, "ABC", "count"), [])


if __name__ == "__main__":
    unittest.main()
