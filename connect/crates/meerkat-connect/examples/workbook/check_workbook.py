"""Exercise the packaged server over MCP and read the output with openpyxl."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
import zipfile

from openpyxl import load_workbook

from package import build


class Workbook(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name).resolve()
        _, archive = build(root / "first")
        _, rebuilt = build(root / "second")
        self.assertEqual(archive.read_bytes(), rebuilt.read_bytes())
        self.output = root / "first/output"
        self.path = self.output / "report.xlsx"
        self.script = root / "server.mjs"
        with zipfile.ZipFile(archive) as bundle:
            self.script.write_bytes(bundle.read("server.mjs"))

    def invoke(self, **args):
        node = os.environ.get("CONNECT_FIXTURE_NODE") or shutil.which("node")
        messages = [
            dict(id=1, method="initialize", params={"protocolVersion": "2025-06-18"}),
            dict(method="notifications/initialized"),
            dict(id=2, method="tools/call", params={"name": "save_workbook", "arguments": args}),
        ]
        wire = "".join(json.dumps(dict(jsonrpc="2.0", **m)) + "\n" for m in messages)
        result = subprocess.run([node, self.script, self.output], check=True, timeout=10,
                                input=wire, capture_output=True, text=True)
        init, reply = map(json.loads, result.stdout.splitlines())
        self.assertEqual(init.get("id"), 1)
        self.assertEqual(reply.get("id"), 2)
        return reply

    def test_table(self):
        data = dict(headers=["Source", "Amount", "Approved", "Notes"],
                    rows=[["=1+1", 0.1, True, None], [" 区 <🦊> &\n ", 0.2, False, "001"]],
                    sum_columns=["Amount"])
        result = self.invoke(**data)["result"]
        self.assertEqual(json.loads(result["content"][0]["text"])["totals"],
                         [{"column": "Amount", "value": 0.3}])
        self.assertEqual(self.path.stat().st_mode & 0o777, 0o600)
        sheet = load_workbook(self.path).active
        self.assertEqual(sheet["A2"].data_type, "s")
        self.assertEqual([list(row) for row in sheet.values],
                         [data["headers"], *data["rows"], [None, 0.3, None, None]])
        before = self.path.read_bytes()
        self.assertTrue(self.invoke(headers=["X"], rows=[[2]])["result"]["isError"])
        self.assertEqual(self.path.read_bytes(), before)
        self.assertEqual(list(self.output.iterdir()), [self.path])

    def test_invalid_inputs_leave_no_file(self):
        for args in [
            {"rows": []}, {"rows": [[1, 2]]}, {"headers": ["x", "x"]},
            {"headers": [""]}, {"rows": [[1e-7]]}, {"rows": [[10**15]]},
            {"rows": [["\x01"]]}, {"rows": [["x" * 4097]]}, {"rows": [[1]] * 1001},
            {"rows": [["12"]], "sum_columns": ["x"]}, {"sum_columns": ["missing"]},
            {"sum_columns": ["x", "x"]}, {"sum_columns": ["x"], "rows": [[10**14]] * 10},
            {"path": "other.xlsx"},
        ]:
            request = {"headers": ["x"], "rows": [[1]], **args}
            self.assertEqual(self.invoke(**request)["error"]["code"], -32602)
        self.assertFalse(self.path.exists())

    def test_multiple_totals_and_limits(self):
        headers = list("ABCDEFGHIJKLMNOPQRSTUVWXYZ")
        row = [-0.125, *(["a"] * 24), 42]
        result = self.invoke(headers=headers, rows=[row] * 1000, sum_columns=["A", "Z"])
        self.assertIn("result", result)
        sheet = load_workbook(self.path).active
        self.assertEqual(sheet["A1002"].value, -125)
        self.assertEqual(sheet["Z1002"].value, 42000)
        self.assertIsNone(sheet["C1002"].value)

    def test_private_output(self):
        self.output.chmod(0o755)
        self.assertTrue(self.invoke(headers=["x"], rows=[[1]])["result"]["isError"])
        self.assertFalse(self.path.exists())


if __name__ == "__main__":
    unittest.main()
