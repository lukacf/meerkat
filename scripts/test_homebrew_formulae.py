"""Run with python3 scripts/test_homebrew_formulae.py. No tap or network needed."""

import hashlib
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ACTION = Path(__file__).resolve().parents[1] / ".github/actions/update-homebrew"
TARGETS = (
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
)
PARTS = {"rkat-cli": "rkat", "rkat-mcp": "rkat-mcp", "rkat-rest": "rkat-rest", "rkat-rpc": "rkat-rpc"}


def checksums(version):
    names = (
        f"{binary}-{version}-{target}.tar.gz"
        for binary in PARTS.values()
        for target in TARGETS
    )
    return {name: hashlib.sha256(name.encode()).hexdigest() for name in names}


class HomebrewFormulae(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tap = Path(tmp.name)
        self.bundle = self.tap / "rkat.rb"
        self.bundle.write_text("previous bundle")

    def generate(self, version, manifest):
        path = self.tap / "checksums.sha256"
        path.write_text(manifest)
        return subprocess.run(
            [sys.executable, ACTION / "generate.py", f"v{version}", path, self.tap],
            text=True, capture_output=True,
        )

    def test_initial_split_then_upgrade(self):
        for version in ("1.2.3", "1.2.4"):
            expected = checksums(version)
            result = self.generate(version, "".join(f"{sha}  {name}\n" for name, sha in expected.items()))
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual({p.stem for p in self.tap.glob("*.rb")}, {"rkat", *PARTS})
            for name in ("rkat", *PARTS):
                formula = (self.tap / f"{name}.rb").read_text()
                binaries = set(PARTS.values()) if name == "rkat" else {PARTS[name]}
                conflicts = set(PARTS) if name == "rkat" else {"rkat"}
                self.assertIn(f'version "{version}"', formula)
                self.assertEqual(set(re.findall(r'bin.install "(.*?)"', formula)), binaries)
                self.assertEqual(set(re.findall(r'conflicts_with "lukacf/meerkat/(.*?)"', formula)), conflicts)
                urls = re.findall(r'url "(.*?)"\s+sha256 "(.*?)"', formula)
                self.assertEqual(len(urls), 4 * len(binaries))
                for binary in binaries:
                    for target in TARGETS:
                        filename = f"{binary}-{version}-{target}.tar.gz"
                        url = f"https://github.com/lukacf/meerkat/releases/download/v{version}/{filename}"
                        self.assertIn((url, expected[filename]), urls)

    def test_invalid_release_keeps_old_tap(self):
        entries = [f"{sha}  {name}\n" for name, sha in checksums("1.2.3").items()]
        for problem, case in (
            ("missing", entries[:-1]),
            ("duplicate", entries + entries[:1]),
            ("malformed", ["bad" + entries[0], *entries[1:]]),
        ):
            with self.subTest(problem=problem):
                self.assertNotEqual(self.generate("1.2.3", "".join(case)).returncode, 0)
                self.assertEqual(list(self.tap.glob("*.rb")), [self.bundle])
                self.assertEqual(self.bundle.read_text(), "previous bundle")


if __name__ == "__main__":
    unittest.main()
