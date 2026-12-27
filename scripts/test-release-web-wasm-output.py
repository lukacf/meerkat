"""Offline tests of Web SDK release selection from a Bazel execution log."""

import hashlib
import json
from pathlib import Path
import runpy
import tempfile
import unittest

select = runpy.run_path(str(Path(__file__).with_name("release-web-wasm-output.py")))["select"]


class WebWasmSelection(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name).resolve()
        self.log = self.base / "web-wasm-execution.json"
        (self.base / "sdks/web").mkdir(parents=True)
        (self.base / "sdks/web/package.json").write_text('{"version":"1.0.0"}')
        (self.base / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.97.0"')
        (self.base / "Cargo.lock").write_bytes(b"lock")
        self.root = self.base / "execroot/_main"
        out = self.root / "bazel-out/k8-fastbuild/bin/tools/buildbuddy"
        out.mkdir(parents=True)
        self.wasm = out / "meerkat_web_runtime.wasm"
        self.wasm.write_bytes(b"module")
        self.sidecar = out / "meerkat_web_runtime.metrics.json"
        self.metrics = dict(wasm_sha256=hashlib.sha256(b"module").hexdigest(),
                            cargo_lock_sha256=hashlib.sha256(b"lock").hexdigest(),
                            version="1.0.0", rustc="rustc 1.97.0 (test)", elapsed_seconds=2,
                            cargo_jobs=4, peak_rss_kib=4096)
        self.sidecar.write_text(json.dumps(self.metrics))

    def record(self, **fields):
        outputs = [dict(path=str(p.relative_to(self.root)), digest=dict(
            sizeBytes=str(p.stat().st_size), hash=hashlib.sha256(p.read_bytes()).hexdigest()))
            for p in (self.wasm, self.sidecar)]
        action = dict(mnemonic="ReleaseWebWasm", exitCode=0, status="", runner="remote",
                      cacheHit=False, actualOutputs=outputs, targetLabel="//tools/buildbuddy:release_web_wasm")
        return json.dumps(action | fields, indent=2)

    def test_remote_link_and_remote_reuse(self):
        for fields in ({}, dict(cacheHit=True, runner="remote cache hit")):
            self.log.write_text('{"mnemonic":"Other"}\n' + self.record(**fields))
            self.assertEqual(select(self.base, self.base), self.wasm)

    def test_ambiguous_or_ineligible(self):
        for text in [self.record() * 2, "", self.record(runner="processwrapper-sandbox"),
                     self.record(runner="disk cache hit", cacheHit=True),
                     self.record(exitCode=2), self.record(targetLabel="//:other"),
                     self.record(actualOutputs=[])]:
            self.log.write_text(text)
            with self.assertRaises(ValueError):
                select(self.base, self.base)

    def test_output_changed_after_build(self):
        self.log.write_text(self.record())
        self.wasm.write_bytes(b"edited")
        with self.assertRaisesRegex(ValueError, "mismatch"):
            select(self.base, self.base)

    def test_other_source_or_toolchain(self):
        for name in ("version", "rustc", "wasm_sha256", "cargo_lock_sha256"):
            self.sidecar.write_text(json.dumps(self.metrics | {name: "different"}))
            self.log.write_text(self.record())
            with self.assertRaisesRegex(ValueError, "inputs differ"):
                select(self.base, self.base)


if __name__ == "__main__":
    unittest.main()
