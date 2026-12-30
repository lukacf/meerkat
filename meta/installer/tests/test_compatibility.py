"""Run offline with python3 -B -m unittest discover -s tests -p test_compatibility.py."""
import contextlib
from copy import deepcopy
import hashlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from launchkit import compatibility as doctor
from launchkit import native_prefix_receipt, runtime_selection


def write_json(path, data):
    raw = json.dumps(data).encode()
    path.write_bytes(raw)
    return hashlib.sha256(raw).hexdigest()


class CompatibilityTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.receipt = self.root / "receipt.json"
        self.inputs = json.loads(doctor.INPUTS.read_bytes())
        self.entry = self.inputs["targets"]["linux-x86_64"]
        self.selection = self.entry["selection"]

    def test_clean_checkout_distinguishes_published_proposed_and_source(self):
        output = io.StringIO()
        with (contextlib.redirect_stdout(output), patch("socket.socket") as network,
              patch("subprocess.Popen") as process):
            doctor.main([])
            process.assert_not_called()
            network.assert_not_called()
        report = json.loads(output.getvalue())
        release = report["published"]
        self.assertEqual(release["tag"], "meta-installer-v0.3.1")
        self.assertEqual(release["inputs_sha256"], "c1ea57e223cf5448e247a87efa517cac4d4ef0f70afe42c51ab509d6f538faf5")
        self.assertEqual(release["guide"]["meta"], "0.9.3")
        self.assertEqual(release["guide"]["core"], "0.9.3")
        for item in ("meta", "toolkit", "gateway"):
            self.assertEqual(release["application"][item]["version"], "0.9.10")
        self.assertEqual(release["provider_adapter"]["version"], "0.9.10")
        self.assertEqual(report["source"]["guide_meta"], doctor.guide_sdk.SELECTED_VERSION)
        self.assertEqual(report["proposed"]["guide"]["meta"], self.inputs["guide"]["version"])
        self.assertEqual(report["proposed"]["application"]["assembly_pin"], "match")
        self.assertEqual(report["checks"]["installed_vs_release"], "unknown")
        self.assertEqual(report["checks"]["persisted_state_compatibility"], "unknown")

    def test_proposed_mismatch_and_unknown_artifacts_are_independent(self):
        path = self.root / "inputs.json"
        self.inputs["guide"]["version"] = "0.0.1"
        self.selection["meta"]["version"] = "999.0.0"
        self.selection["toolkit_wheel"]["sha256"] = "1" * 64
        write_json(path, self.inputs)
        report = doctor.report(inputs=path)
        self.assertEqual(report["checks"]["guide_vs_source"], "mismatch")
        app = report["proposed"]["application"]
        self.assertEqual(app["assembly_pin"], "unknown")
        self.assertEqual(app["meta"]["reader_version"], "unsupported")
        self.assertEqual(app["toolkit"]["wheel_pin"], "mismatch")
        self.assertNotIn("gateway", app)
        self.assertEqual(report["published"]["guide"]["meta"], "0.9.3")

    def test_receipt_selection_alone_never_becomes_an_installed_proof(self):
        write_json(self.receipt, {"runtime_candidate": self.selection, "destination": "/do/not/open",
            "logs": ["PRIVATE"], "status": "running", "runtime_pid": 123})
        result = doctor.report(receipt=self.receipt)
        installed = result["installed"]
        self.assertEqual(installed["install_vs_receipt"], "unknown")
        self.assertEqual(installed["live_runtime"], "unknown")
        self.assertNotIn("disk_selection", installed)
        self.assertNotIn("PRIVATE", json.dumps(result))
        self.assertNotIn("/do/not/open", json.dumps(result))
        self.assertNotIn(self.selection["artifact_root"], json.dumps(result))

    def test_installed_readbacks_digest_drift_and_schema(self):
        app = doctor.report()["proposed"]["application"]
        proof = {"source": "meta-toolkit-product", "version": self.selection["meta"]["version"],
            "platform": app["platform"], "catalog_sha256": app["catalog_sha256"],
            "assembly_sha256": app["assembly_sha256"], "archive_sha256": app["gateway"]["archive_sha256"],
            "prefix_inventory_sha256": "a" * 64, "resources_sha256": app["gateway"]["resources_sha256"],
            "binaries": {"toolkit_gateway": {"binary_sha256": app["gateway"]["sha256"]}},
            "sdk": {name: self.selection[name] for name in ("meta", "toolkit")}}
        startup = deepcopy(proof)
        startup["sdk"]["meta"]["sha256"] = "f" * 64
        prefix = self.root / "pending"
        named = write_json(prefix, {"schema": native_prefix_receipt.SCHEMA,
            "inventory_sha256": proof["prefix_inventory_sha256"],
            "runtime_candidate_sha256": native_prefix_receipt.selection_sha256(self.selection)})
        prefix.rename(self.root / f"native-prefix-receipt-{named}.json")
        write_json(self.receipt, {"runtime_candidate": self.selection,
            "installed_candidate_runtime_proof": proof, "startup_candidate_runtime_proof": startup,
            "native_prefix_receipt_sha256": named})
        write_json(self.root / "runtime-candidate.json", self.selection)
        write_json(self.root / "deployment.json", {"schemaVersion": 2, "mobkitVersion": proof["version"],
            "runtimeCandidate": runtime_selection.selected_runtime_marker(
                runtime_selection.parse_candidate_selection(self.selection))})
        setup = self.root / "application-setup.json"
        write_json(setup, {"schema": 4, "input_sha256": "c" * 64, "realm": "PRIVATE"})
        gateway = self.root / ".bin/meerkat-connect-linux-x86_64/bin/toolkit_gateway"
        gateway.parent.mkdir(parents=True)
        gateway.write_bytes(b"inert fixture")
        gateway.chmod(0o755)

        def snapshot():
            return {p: (p.read_bytes(), p.stat().st_mtime_ns) for p in self.root.rglob("*") if p.is_file()}

        before = snapshot()
        report = doctor.report(receipt=self.receipt, destination=self.root, setup=setup, adapter=gateway)
        self.assertEqual(snapshot(), before)
        self.assertNotIn("PRIVATE", json.dumps(report))
        item = report["installed"]
        self.assertEqual(item["install_vs_receipt"], "match")
        self.assertEqual(item["prelaunch_vs_receipt"], "mismatch")
        self.assertEqual(item["disk_vs_receipt"], "match")
        self.assertEqual(item["deployment"]["schema"], 2)
        self.assertEqual(item["deployment"]["marker_vs_selection"], "match")
        self.assertEqual(item["application_setup"]["schema"], 4)
        self.assertEqual(item["prefix_inventory"]["receipt_binding"], "match")
        self.assertEqual(item["prefix_inventory"]["schema_vs_reader"], "match")
        self.assertEqual(item["gateway_on_disk"]["vs_install_proof"], "mismatch")
        self.assertEqual(report["checks"]["installed_vs_proposed"], "match")
        self.assertEqual(report["checks"]["adapter_vs_proposed"], "mismatch")
        proof["binaries"]["toolkit_gateway"].clear()
        write_json(self.receipt, {"runtime_candidate": self.selection, "installed_candidate_runtime_proof": proof})
        incomplete = doctor.report(receipt=self.receipt)
        self.assertEqual(incomplete["checks"]["installed_vs_proposed"], "unknown")
        self.assertEqual(incomplete["installed"]["install_vs_receipt"], "unknown")
        proof["binaries"]["toolkit_gateway"]["binary_sha256"] = "d" * 64
        write_json(self.receipt, {"installed_candidate_runtime_proof": proof})
        self.assertEqual(doctor.report(receipt=self.receipt)["checks"]["installed_vs_proposed"], "mismatch")

    def test_ordinary_receipt_has_its_own_reader_and_gateway(self):
        selection = {k: v for k, v in self.selection.items()
            if k not in {"toolkit", "toolkit_wheel", "assembly", "source_manifest"}}
        selection["format"] = runtime_selection.META_SELECTION_FORMAT
        selection["gateway"] = {"sha256": "f" * 64, "size": 100, "path": "/external/rpc_gateway"}
        selection["meta"]["version"] = "0.9.26"
        proof = {"source": "meta-product", "version": "0.9.26",
            "platform": "x86_64-unknown-linux-gnu", "catalog_sha256": selection["model_catalog"]["sha256"],
            "binaries": {"rpc_gateway": {"binary_sha256": "f" * 64}}, "sdk": {"meta": selection["meta"]}}
        write_json(self.receipt, {"runtime_candidate": selection, "installed_candidate_runtime_proof": proof})
        report = doctor.report(receipt=self.receipt)
        item = report["installed"]
        self.assertEqual(item["install_vs_receipt"], "match")
        self.assertEqual(item["receipt_selection"]["meta"]["reader_version"], "supported")
        self.assertNotIn("toolkit", item["receipt_selection"])
        self.assertEqual(report["checks"]["installed_vs_release"], "mismatch")
        self.assertNotIn("/external", json.dumps(report))

    def test_unknown_schema_and_absent_target_do_not_borrow_current_pins(self):
        path = self.root / "future.json"
        write_json(path, {**self.inputs, "schema_version": True})
        report = doctor.report(inputs=path)
        self.assertEqual(report["proposed"]["status"], "unknown")
        self.assertEqual(report["checks"]["guide_vs_source"], "unknown")
        self.assertNotIn("application", report["proposed"])
        self.inputs["targets"].clear()
        write_json(path, self.inputs)
        report = doctor.report(inputs=path)
        self.assertEqual(report["proposed"]["application"]["status"], "unknown")
        self.assertEqual(report["checks"]["guide_gateway_vs_guide"], "unknown")
        self.assertEqual(report["published"]["application"]["gateway"]["version"], "0.9.10")

    def test_invalid_records_do_not_leak_or_erase_other_sections(self):
        for data in (b'{"runtime_candidate":{},"runtime_candidate":{}}', b'[]', b'PRIVATE'):
            self.receipt.write_bytes(data)
            report = doctor.report(receipt=self.receipt, inputs=self.receipt)
            self.assertIsNone(report["installed"]["receipt_sha256"])
            self.assertEqual(report["checks"]["guide_vs_source"], "unknown")
            self.assertEqual(report["published"]["tag"], "meta-installer-v0.3.1")
        link = self.root / "link"
        link.symlink_to(doctor.INPUTS)
        self.assertIsNone(doctor.report(receipt=link)["installed"]["receipt_sha256"])
        write_json(self.receipt, {"runtime_candidate": {"format": {}},
            "installed_candidate_runtime_proof": {"source": "meta-product", "platform": "PRIVATE",
                "version": "PRIVATE", "sdk": {"meta": {"sha256": "PRIVATE"}}}})
        self.assertNotIn("PRIVATE", json.dumps(doctor.report(receipt=self.receipt)))
