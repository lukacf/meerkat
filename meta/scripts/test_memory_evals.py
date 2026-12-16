#!/usr/bin/env python3
"""Focused tests for scripts/memory-evals: profile loading and the
placeholder check of prompt bundles."""

import importlib.machinery
import importlib.util
import unittest
from pathlib import Path
from unittest.mock import patch


REPO_ROOT = Path(__file__).resolve().parent.parent
SCRIPT = REPO_ROOT / "scripts" / "memory-evals"
LOADER = importlib.machinery.SourceFileLoader("memory_evals", str(SCRIPT))
SPEC = importlib.util.spec_from_loader(LOADER.name, LOADER)
MEMORY_EVALS = importlib.util.module_from_spec(SPEC)
LOADER.exec_module(MEMORY_EVALS)


class CalibrationCommandTests(unittest.TestCase):
    def test_mock_lanes_select_the_package_that_owns_the_binary(self):
        for stage in ("distiller", "steward", "hygienist"):
            with self.subTest(stage=stage), patch.dict("os.environ", clear=True):
                command = getattr(MEMORY_EVALS, f"{stage}_eval_cmd")()
                self.assertEqual(command[0], str(REPO_ROOT / "scripts" / "repo-cargo"))
                self.assertEqual(command[command.index("-p") + 1], "meerkat-meta")
                self.assertEqual(command[command.index("--bin") + 1], f"{stage}-eval")

    def test_prebuilt_calibration_overrides_still_bypass_cargo(self):
        for stage in ("distiller", "steward", "hygienist"):
            key = f"MEMORY_EVALS_{stage.upper()}_EVAL"
            binary = f"/prebuilt/{stage}-eval"
            with self.subTest(stage=stage), patch.dict("os.environ", {key: binary}):
                self.assertEqual(getattr(MEMORY_EVALS, f"{stage}_eval_cmd")(), (binary,))


class ProfileTomlCompatibilityTests(unittest.TestCase):
    def test_fallback_decodes_current_profiles_with_expected_types(self):
        expected_stages = {"selector", "distiller", "steward", "hygienist"}
        actual_stages = set()

        for path in sorted((REPO_ROOT / "tests" / "memory-evals" / "profiles").glob("*.toml")):
            profile = MEMORY_EVALS.parse_profile_toml(
                path.read_text(), force_fallback=True
            )
            actual_stages.add(profile["stage"])
            self.assertIsInstance(profile["version"], str)
            self.assertIsInstance(profile["model"], str)
            self.assertIsInstance(profile["prompt_bundle"], str)
            self.assertIsInstance(profile["params"], dict)
            self.assertIsInstance(profile["params"]["temperature"], float)

        self.assertEqual(actual_stages, expected_stages)

    @unittest.skipIf(MEMORY_EVALS._tomllib is None, "stdlib tomllib unavailable")
    def test_fallback_matches_stdlib_for_current_profiles(self):
        for path in sorted((REPO_ROOT / "tests" / "memory-evals" / "profiles").glob("*.toml")):
            text = path.read_text()
            self.assertEqual(
                MEMORY_EVALS.parse_profile_toml(text, force_fallback=True),
                MEMORY_EVALS.parse_profile_toml(text),
                path.name,
            )

    def test_fallback_preserves_scalar_semantics_and_inline_comments(self):
        profile = MEMORY_EVALS.parse_profile_toml(
            """
stage = "selector # primary"
version = '1'
model = "provider=model"
prompt_bundle = "prompts/selector-v0.md" # resolved from the eval root
escaped = "line\\nnext"

[params]
temperature = 0.0
max_output_tokens = 2_048
shuffle_manifest = true
penalty = -1.25e+2
""",
            force_fallback=True,
        )

        self.assertEqual(profile["stage"], "selector # primary")
        self.assertEqual(profile["model"], "provider=model")
        self.assertEqual(profile["escaped"], "line\nnext")
        self.assertEqual(profile["params"]["max_output_tokens"], 2048)
        self.assertIs(profile["params"]["shuffle_manifest"], True)
        self.assertEqual(profile["params"]["penalty"], -125.0)

    def test_fallback_rejects_duplicate_keys(self):
        with self.assertRaisesRegex(
            MEMORY_EVALS.ProfileTomlDecodeError, "duplicate key `stage`"
        ):
            MEMORY_EVALS.parse_profile_toml(
                'stage = "selector"\nstage = "distiller"\n', force_fallback=True
            )

    def test_fallback_rejects_richer_toml_instead_of_misparsing_it(self):
        with self.assertRaisesRegex(
            MEMORY_EVALS.ProfileTomlDecodeError, "unsupported value"
        ):
            MEMORY_EVALS.parse_profile_toml(
                'stage = "selector"\nmodels = ["a", "b"]\n', force_fallback=True
            )


class BundlePlaceholderTests(unittest.TestCase):
    """A placeholder counts where a bundle is sent: the comment the bundle
    opens with is for its maintainers and is not sent."""

    def test_the_opening_comment_is_no_part_of_what_is_sent(self):
        bundle = (
            "# A bundle\n\n<!--\nFor maintainers. Placeholders:\n"
            "  {{text}} the text\n-->\n\nYou are a stage.\n\n{{text}}\n"
        )
        self.assertEqual(
            MEMORY_EVALS.bundle_parts_as_sent(bundle),
            ("# A bundle\n\n", "You are a stage.\n\n{{text}}\n"),
        )
        # No title: the comment opens the bundle.
        self.assertEqual(
            MEMORY_EVALS.bundle_parts_as_sent("<!-- note: {{text}} -->\n\n\nBody {{text}}"),
            ("", "Body {{text}}"),
        )
        # Text after the comment on its last line is kept.
        self.assertEqual(
            MEMORY_EVALS.bundle_parts_as_sent("<!-- note --> You are a stage.\n"),
            ("", " You are a stage.\n"),
        )

    def test_only_a_comment_that_opens_the_bundle_is_left_out(self):
        for whole in (
            # A comment below the first line of text is the bundle's own.
            "You are a stage.\n<!-- kept -->\n{{text}}",
            # A comment that is never closed is no comment.
            "# Title\n\n<!-- never closed\nBody {{text}}",
            # A bundle without a comment is sent whole.
            "# Title\n\nBody\n",
            "",
        ):
            self.assertEqual(MEMORY_EVALS.bundle_parts_as_sent(whole), (whole, ""), whole)

    def test_a_placeholder_in_the_opening_comment_alone_is_missing(self):
        bundle = "# A bundle\n\n<!-- {{one}} and {{two}} -->\n\nBody {{one}}\n"
        self.assertEqual(
            MEMORY_EVALS.missing_bundle_placeholders(bundle, ("{{one}}", "{{two}}")),
            ["{{two}}"],
        )
        # In the title, and in a bundle without a comment.
        self.assertEqual(
            MEMORY_EVALS.missing_bundle_placeholders(
                "# {{one}}\n\n<!-- note -->\nBody", ("{{one}}",)
            ),
            [],
        )
        self.assertEqual(
            MEMORY_EVALS.missing_bundle_placeholders("Body {{two}}", ("{{one}}", "{{two}}")),
            ["{{one}}"],
        )

    def test_the_bundles_of_the_corpus_hold_their_placeholders_where_they_are_sent(self):
        prompts = REPO_ROOT / "tests" / "memory-evals" / "prompts"
        for name, placeholders in (
            ("selector-v0.md", MEMORY_EVALS.SELECTOR_PROMPT_PLACEHOLDERS),
            ("distiller-v0.md", MEMORY_EVALS.DISTILLER_PROMPT_PLACEHOLDERS),
            ("hygienist-v0.md", MEMORY_EVALS.HYGIENIST_PROMPT_PLACEHOLDERS),
        ):
            text = (prompts / name).read_text()
            self.assertEqual(
                MEMORY_EVALS.missing_bundle_placeholders(text, placeholders), [], name
            )
            before, after = MEMORY_EVALS.bundle_parts_as_sent(text)
            self.assertNotIn("<!--", before + after, name)
            self.assertLess(len(before + after), len(text), name)

    def test_a_profile_whose_bundle_names_a_placeholder_in_its_comment_alone_is_a_violation(self):
        import tempfile
        from unittest import mock

        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            evals_dir = root / "tests" / "memory-evals"
            (evals_dir / "prompts").mkdir(parents=True)
            (evals_dir / "profiles").mkdir()
            (evals_dir / "prompts" / "own.md").write_text(
                "# Own bundle\n\n<!--\n{{transcript}} {{protected_ranges}}\n-->\n\n"
                "Transcript:\n{{transcript}}\n"
            )
            profile = evals_dir / "profiles" / "own.toml"
            profile.write_text(
                'stage = "hygienist"\nversion = "0"\nmodel = "a-model"\n'
                'prompt_bundle = "prompts/own.md"\n\n'
                "[params]\ntemperature = 0.0\n"
            )
            violations = []
            with mock.patch.object(MEMORY_EVALS, "REPO_ROOT", root), mock.patch.object(
                MEMORY_EVALS, "EVALS_DIR", evals_dir
            ):
                MEMORY_EVALS.validate_profile(profile, violations)
        self.assertEqual(len(violations), 1, violations)
        self.assertIn(
            "hygienist prompt bundle missing placeholder `{{protected_ranges}}`",
            violations[0],
        )


if __name__ == "__main__":
    unittest.main()
