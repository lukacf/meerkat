#!/usr/bin/env python3
"""Offline version preparation against a reduced workspace. No Cargo, npm or network."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import sync_connect_forge_versions as sync


class ProjectionTests(unittest.TestCase):
    def put(self, path, body):
        path = self.root / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(body, encoding="utf-8")

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        subprocess.run(["git", "init", "--quiet"], cwd=self.root, check=True)
        for name in (
            "scripts/require-python", "scripts/bump-sdk-versions.sh", "meta/scripts/bump-sdk-versions.sh",
            "scripts/sync_connect_forge_versions.py", "connect/scripts/render-docs-mirror.py",
        ):
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(sync.ROOT / name, self.root / name)
        self.put("Cargo.toml", '[workspace]\nmembers = ["connect/crates/*"]\n[workspace.package]\nversion = "2.3.4"\n')
        for name in ("meerkat-connect", "new-crate"):
            self.put(f"connect/crates/{name}/Cargo.toml",
                     f'[package]\nname = "{name}"\nversion = "1.0.0"\n[dependencies.other]\nversion = "1.0.0"\n')
        self.put("connect/sdk/python/pyproject.toml", '[project]\nname = "meerkat-toolkit"\nversion = "1.0.0"\n')
        self.put("meta/installer/pyproject.toml",
                 '[project]\nname = "meta-forge"\nversion = "0.1.0"\ndependencies = ["example-package==2.3.3"]\n')
        self.put("meta/sdk/python/pyproject.toml", '[project]\nname = "meerkat-meta"\nversion = "2.3.3"\n')
        self.put("connect/docs/site/docs.json", '{"navigation":{"tabs":[]}}')
        self.put("docs/docs.json", sync.encode({"navigation": {"products": [{"product": "Connect", "tabs": []}]}}))
        toolkit = {"name": "@rkat/toolkit", "version": "1.0.0"}
        self.put(sync.TYPESCRIPT / "package.json", sync.encode(toolkit))
        packages = {"": toolkit, "node_modules/foreign": {"version": "1.0.0", "integrity": "unchanged"}}
        for directory, name in (("sdks/typescript", "@rkat/sdk"), ("meta/sdk/typescript", "@rkat/meta-sdk")):
            self.put(directory + "/package.json", sync.encode({"name": name, "version": "2.3.3"}))
            packages["../../../" + directory] = {"name": name, "version": "1.0.0"}
        self.put(sync.LOCK, sync.encode({**toolkit, "lockfileVersion": 3, "packages": packages}))

    def bump(self, product):
        script = self.root / product / "scripts/bump-sdk-versions.sh"
        return subprocess.run([str(script), "2.3.4"], cwd=self.root, check=True, text=True,
                              env={**os.environ, "PYTHON": sys.executable}, stdout=subprocess.PIPE).stdout

    def test_core_then_meta(self):
        self.bump(".")
        self.assertIn("moved in-repo pins in " + str(sync.LOCK), self.bump("meta"))
        self.assertEqual(sync.project(self.root, "2.3.4"), {})
        lock = sync.read_json(self.root / sync.LOCK)
        self.assertEqual(lock["version"], "2.3.4")
        for key in ("", "../../../sdks/typescript", "../../../meta/sdk/typescript"):
            self.assertEqual(lock["packages"][key]["version"], "2.3.4")
        self.assertEqual(lock["packages"]["node_modules/foreign"], {"version": "1.0.0", "integrity": "unchanged"})
        self.assertEqual(sync.read_json(self.root / "docs/connect/_source.json")["connect_source_version"], "2.3.4")
        self.assertIn('[dependencies.other]\nversion = "1.0.0"', (self.root / "connect/crates/new-crate/Cargo.toml").read_text())

    def test_meta_then_core(self):
        self.bump("meta")
        self.assertIn('version = "0.1.0"', (self.root / "meta/installer/pyproject.toml").read_text())
        self.bump(".")
        self.assertEqual(sync.project(self.root, "2.3.4"), {})
        forge = (self.root / "meta/installer/pyproject.toml").read_text()
        self.assertIn('version = "2.3.4"', forge)
        self.assertIn('example-package==2.3.3', forge)
        self.assertIn('version = "2.3.4"', (self.root / "connect/sdk/python/pyproject.toml").read_text())

    def test_wrong_version_and_nonliteral_member_refused(self):
        with self.assertRaisesRegex(ValueError, "workspace.package.version"):
            sync.project(self.root, "2.3.5")
        self.put("connect/crates/new-crate/Cargo.toml", '[package]\nname = "new-crate"\nversion.workspace = true\n')
        with self.assertRaisesRegex(ValueError, "literal"):
            sync.project(self.root, "2.3.4")

    def test_incomplete_lock_stops_before_changing_manifests(self):
        lock = sync.read_json(self.root / sync.LOCK)
        del lock["packages"][""]
        self.put(sync.LOCK, sync.encode(lock))
        result = subprocess.run([sys.executable, "scripts/sync_connect_forge_versions.py", "--write", "2.3.4"],
                                cwd=self.root, text=True, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Connect/Forge version sync", result.stderr)
        self.assertIn('version = "0.1.0"', (self.root / "meta/installer/pyproject.toml").read_text())

    def test_lock_check_ignores_registry_namesakes(self):
        rows = '[[package]]\nname = "meerkat-connect"\nversion = "2.3.4"\n'
        rows += '[[package]]\nname = "new-crate"\nversion = "2.3.4"\nsource = "registry"\n'
        self.put("Cargo.lock", rows)
        with self.assertRaisesRegex(ValueError, "new-crate"):
            sync.verify_cargo_lock(self.root, "2.3.4")
        self.put("Cargo.lock", rows + '[[package]]\nname = "new-crate"\nversion = "2.3.4"\n')
        sync.verify_cargo_lock(self.root, "2.3.4")


if __name__ == "__main__":
    unittest.main()
