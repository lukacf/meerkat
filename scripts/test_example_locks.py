#!/usr/bin/env python3
"""Offline contract checks using real Cargo resolution, without compilation."""

import importlib.util
from pathlib import Path
import os
import subprocess
import sys
import tempfile
import unittest


REPO = Path(__file__).resolve().parents[1]
CARGO = REPO / "scripts/repo-cargo"
HELPER = REPO / "scripts/example-locks.py"


def load_helper():
    """scripts/example-locks.py as a module: its `manifests` lists the
    standalone example workspaces and its `tomllib` is the parser the lock
    checks use."""
    scripts = str(REPO / "scripts")
    if scripts not in sys.path:
        sys.path.insert(0, scripts)
    spec = importlib.util.spec_from_file_location("example_locks", HELPER)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def profile_differences(expected, actual, path):
    """Each setting of `expected`, a profile table of the root manifest with
    its nested tables, that `actual` lacks or sets to another value."""
    differences = []
    for key, value in expected.items():
        here = f"{path}.{key}"
        if isinstance(value, dict):
            inner = actual.get(key)
            differences.extend(profile_differences(value, inner if isinstance(inner, dict) else {}, here))
        elif key not in actual:
            differences.append(f"{here} is missing (the root sets {value!r})")
        elif actual[key] != value:
            differences.append(f"{here} is {actual[key]!r} (the root sets {value!r})")
    return differences


class ExampleLocksTests(unittest.TestCase):
    def run_command(self, command, root, expected=0):
        result = subprocess.run(
            command, cwd=root,
            env={**os.environ, "CARGO": str(CARGO), "RUST_LANE_ID": "example-lock-contract",
                 "CARGO_NET_OFFLINE": "true", "GITHUB_ACTIONS": "false"},
            text=True, capture_output=True, timeout=60, check=False,
        )
        self.assertEqual(result.returncode, expected, result.stdout + result.stderr)
        return result

    def test_release_drift_fails_gate_then_refreshes_and_stages_only_example_lock(self):
        with tempfile.TemporaryDirectory(prefix="example lock contract ") as directory:
            root = Path(directory)
            (root / "Cargo.toml").write_text('[workspace]\nmembers=["shared"]\nresolver="2"\n')
            shared = root / "shared"
            (shared / "src").mkdir(parents=True)
            (shared / "src/lib.rs").write_text("")
            shared_manifest = shared / "Cargo.toml"
            manifest = '[package]\nname="example-shared"\nversion="{version}"\nedition="2021"\n'
            shared_manifest.write_text(manifest.format(version="0.1.0"))
            example = root / "examples/standalone with spaces"
            (example / "src").mkdir(parents=True)
            (example / "src/main.rs").write_text("fn main() {}\n")
            (example / "Cargo.toml").write_text(
                '[package]\nname="standalone-example"\nversion="0.1.0"\nedition="2021"\n'
                '[dependencies]\nexample-shared={path="../../shared"}\n[workspace]\n'
            )
            # A workspace-member-like manifest does not own an independent lock.
            member = root / "examples/member"
            member.mkdir()
            (member / "Cargo.toml").write_text(
                '[package]\nname="member"\nversion="0.1.0"\nedition="2021"\n'
            )
            helper = [sys.executable, str(HELPER)]
            root_metadata = [str(CARGO), "metadata", "--format-version", "1",
                             "--manifest-path", str(root / "Cargo.toml")]
            self.run_command(root_metadata, root)
            self.run_command([*helper, "refresh", "--root", str(root)], root)
            lock = example / "Cargo.lock"
            before = lock.read_bytes()
            self.run_command([*helper, "check", "--root", str(root)], root)
            shared_manifest.write_text(manifest.format(version="0.2.0"))
            self.run_command(root_metadata, root)
            root_lock = (root / "Cargo.lock").read_bytes()
            result = self.run_command(
                ["bash", str(REPO / "scripts/verify-lock-consistency.sh"), str(root)], root, 1,
            )
            self.assertIn("example lock check failed", result.stderr)
            self.assertEqual(lock.read_bytes(), before, "Checking must not heal a stale lock")
            self.run_command(["git", "init", "--quiet"], root)
            self.run_command([*helper, "refresh", "--stage", "--root", str(root)], root)
            self.assertNotEqual(lock.read_bytes(), before)
            self.assertEqual((root / "Cargo.lock").read_bytes(), root_lock)
            self.run_command([*helper, "check", "--root", str(root)], root)
            staged = self.run_command(["git", "diff", "--cached", "--name-only"], root)
            self.assertEqual(staged.stdout.strip(), "examples/standalone with spaces/Cargo.lock")
            lock.unlink()
            self.run_command([*helper, "check", "--root", str(root)], root, 1)
            self.assertFalse(lock.exists(), "A missing lock must not be silently created by check")

    def test_release_hook_routes_refresh_before_sentinel(self):
        hook = (REPO / "scripts/release-hook.sh").read_text()
        refresh = 'CARGO="$CARGO" "$PYTHON" "$ROOT/scripts/example-locks.py" refresh --stage --root "$ROOT"'
        self.assertEqual(hook.count(refresh), 1)
        self.assertLess(hook.index(refresh), hook.index('echo "$VERSION" > "$SENTINEL"'))


class ExampleProfilesTests(unittest.TestCase):
    def test_standalone_example_workspaces_carry_the_roots_dev_and_test_profiles(self):
        """An example with a [workspace] table of its own is a Cargo
        workspace of its own, and the root manifest's profiles do not reach
        it. Without them `cargo test` there builds every Meerkat crate with
        Cargo's defaults, full debug information and incremental compilation,
        which the root's test profile turns off. Each setting of the root's
        dev and test profiles, package overrides included, must be in the
        example's manifest with the same value; settings of its own may
        stand beside them."""
        helper = load_helper()
        root = helper.tomllib.loads((REPO / "Cargo.toml").read_text())["profile"]
        manifests = list(helper.manifests(REPO))
        self.assertTrue(manifests, "no standalone example workspace found")
        for manifest in manifests:
            profiles = helper.tomllib.loads(manifest.read_text()).get("profile", {})
            for name in ("dev", "test"):
                with self.subTest(manifest=str(manifest.relative_to(REPO)), profile=name):
                    self.assertEqual(profile_differences(root[name], profiles.get(name, {}), f"profile.{name}"), [])


if __name__ == "__main__":
    unittest.main()
