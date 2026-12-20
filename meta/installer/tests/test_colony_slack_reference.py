"""Offline checks of the independent oracle. No browser session, provider or Slack calls."""
from dataclasses import replace
from decimal import Decimal
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from colony_slack_reference import Mismatch, compare_history, compare_workbook, number_rows, reference


class SlackReferenceTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.data = self.root / "input"
        self.data.mkdir()
        self.meta = {"workspace": "T1", "channel": "C1", "complete": True, "message_count": 4,
                     "frozen_at": "2020-09-14T12:00:00Z", "dates": ["2020-09-13"]}
        self.records = [
            {"type": "message", "ts": "1600000000.000001", "text": "no figures", "reply_count": 1},
            {"type": "message", "ts": "1600000000.000002", "text": "=Sales -2\n+4.2500 and -2 & <x>"},
            {"type": "message", "ts": "1600000000.000003", "thread_ts": "1600000000.000001",
             "text": "=Sales -2\n+4.2500 and -2 & <x>"},
            {"type": "message", "ts": "1600000000.000004", "text": "Code _x005F_ and -0.000001"},
        ]
        self.save()
        self.source = reference(self.data)

    def save(self):
        (self.data / "channel.json").write_text(json.dumps(self.meta))
        (self.data / "2020-09-13.json").write_text(json.dumps(self.records[::-1]))

    def test_reference_inventory_and_threads(self):
        self.assertEqual(self.source.replies, 1)
        self.assertEqual([m["id"] for m in self.source.messages], [m["ts"] for m in self.records])
        for field, value in [("dates", []), ("message_count", 5), ("complete", False),
                             ("frozen_at", "2010-09-13T12:00:00Z")]:
            previous = self.meta[field]
            self.meta[field] = value
            self.save()
            with self.assertRaises(Mismatch):
                reference(self.data)
            self.meta[field] = previous
        for change in [{"ts": self.records[1]["ts"]}, {"reply_count": 2}, {"channel": "C2"}]:
            previous = self.records[0]
            self.records[0] = {**previous, **change}
            self.save()
            with self.assertRaises(Mismatch):
                reference(self.data)
            self.records[0] = previous

    def test_transcribed_channel_keeps_originals_and_requires_real_thread_parent(self):
        separate = self.root / "manual"
        separate.mkdir()
        path = separate / "reference.json"
        info = {**self.meta, "messages": self.source.messages}
        del info["dates"]
        path.write_text(json.dumps(info))
        self.assertEqual(reference(separate), replace(self.source, method="transcribed"))
        for item in ({"thread_ts": "1500000000.000001"}, {"thread_ts": self.records[2]["ts"]},
                     {"id": self.records[1]["ts"]}, {"extra": 1}):
            records = list(self.source.messages)
            records[2] = {**records[2], **item}
            path.write_text(json.dumps({**info, "messages": records}))
            with self.assertRaises(Mismatch):
                reference(separate)

    def test_preflight_redacts_and_never_claims_live_success(self):
        command = [sys.executable, "-B", Path(__file__).with_name("colony_slack_live.py"),
                   "--reference", self.data, "--check-reference"]
        result = subprocess.run(command, capture_output=True, text=True, check=True, timeout=10)
        self.assertEqual(json.loads(result.stdout),
                         {"reference": "export", "messages": 4, "replies": 1, "rows": 8})
        self.assertEqual(result.stderr, "")
        self.records[1]["text"] = "SHOULD_NEVER_BE_LOGGED 1e3"
        self.save()
        failure = subprocess.run(command, capture_output=True, text=True, timeout=10)
        self.assertNotEqual(failure.returncode, 0)
        self.assertNotIn("SHOULD_NEVER_BE_LOGGED", failure.stderr + failure.stdout)

    def test_compare_every_record_even_without_digits(self):
        offer = {"review_id": "one", "details": {"operation": "slack_history",
                 "read": {"identity": "reader", "tool": "channel"},
                 "history": {"channel_id": "C1", "max_requests": 100, "max_messages": 1000, "max_bytes": 524288}}}
        messages = self.source.messages
        history = {"review_id": "one", "identity": "reader", "tool": "channel", "channel_id": "C1",
                   "complete": True, "reason": "exhausted", "requests": 3, "messages": messages}
        self.assertEqual(compare_history(self.source, offer, {"slack_history": history}), 3)
        for change in [{"review_id": "two"}, {"complete": False}, {"channel_id": "C2"}, {"requests": 101},
                       {"tool": "other"}, {"identity": "other"}, {"reason": "coverage_gap"},
                       {"messages": messages[1:]}, {"messages": messages[::-1]},
                       {"messages": [dict(messages[0], text="edited"), *messages[1:]]}]:
            with self.assertRaises(Mismatch):
                compare_history(self.source, offer, {"slack_history": {**history, **change}})

    def test_number_rules(self):
        values = number_rows([{"id": "777", "text": "1,000 and 5-10.25 -000.0000000"}])
        self.assertEqual([v for _, _, v in values], [1, 0, 5, Decimal("-10.25"), 0])
        for text in ("nothing", ".75", "−2", "١", "1e5", "0.0000001", "1000000000000000",
                     "2 " * 1001, "😀" * 2048 + "1"):
            with self.assertRaises(Mismatch):
                number_rows([{"id": "100", "text": text}])

    def test_real_forge_workbook_and_mismatches(self):
        # Exercise the production encoder only on the output side.
        js = """
import { messageNumbers } from './colony-numbers.mjs';
import { workbook } from '../../../connect/crates/meerkat-connect/examples/workbook/xlsx.mjs';
import { readFileSync } from 'node:fs';
const messages = JSON.parse(readFileSync(0, 'utf8')).map(({ id, text }) => ({ id, text }));
process.stdout.write(workbook(messageNumbers(JSON.stringify(messages)).report.table, "Report"));
"""
        out = subprocess.run(["node", "--input-type=module", "-e", js],
                             input=json.dumps(self.source.messages).encode(),
                             cwd=Path(__file__).resolve().parents[1] / "web",
                             capture_output=True, check=True, timeout=15)
        path = self.root / "report.xlsx"
        path.write_bytes(out.stdout)
        compare_workbook(self.source, path)
        rows = self.source.rows
        self.assertEqual([v for _, _, v in rows], [-2, Decimal("4.25"), -2] * 2 + [5, Decimal("-0.000001")])
        key, text, value = rows[0]
        for altered in [rows[1:], rows[::-1], [("other", text, value), *rows[1:]],
                        [(key, text.strip("="), value), *rows[1:]], [(key, text, -value), *rows[1:]]]:
            with self.assertRaises(Mismatch):
                compare_workbook(replace(self.source, rows=altered), path)


if __name__ == "__main__":
    unittest.main()
