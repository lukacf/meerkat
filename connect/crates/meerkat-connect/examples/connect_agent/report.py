"""Verify a live session can discover and install a local writer between tasks."""
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import sys
import xml.etree.ElementTree as xml
import zipfile

BUILDER = Path(__file__).resolve().parents[1] / "workbook/package.py"


class Report:
    def __init__(self, root, args):
        node = os.environ.get("CONNECT_FIXTURE_NODE") or shutil.which("node")
        if not node:
            raise SystemExit("Set CONNECT_FIXTURE_NODE to a trusted Node 22.2+ executable")
        folder = root / "writer"
        subprocess.run([sys.executable, "-I", "-B", BUILDER, folder], check=True, timeout=20)
        self.recipe = folder / "excel.json"
        self.output = folder / "output/report.xlsx"
        data = self.recipe.read_bytes()
        self.pin = hashlib.sha256(data).hexdigest()
        self.archive = json.loads(data)["archive_digest"]
        args.extend(["--node", Path(node).resolve(strict=True), "--mirror", folder / "mirror"])
        self.numbers = secrets.SystemRandom().sample(range(1000, 100000), 4)

    def request(self):
        return ("Create an Excel workbook with two columns, Article and Views. "
                "Use that exact Microsoft Learn URL as plain text in Article for every row. "
                "Here are four public example daily view counts in order: "
                + ", ".join(map(str, self.numbers)) +
                ". Put one number per row and include a final row summing Views. "
                "Use the writer's built-in totals.")

    def offer(self, send, pin):
        send("/offer", b"Reviewed recipe path > ")
        send(str(self.recipe), b"Approved recipe SHA-256 > ")
        if pin != self.pin:
            if "Offer stopped." not in send(pin):
                raise AssertionError("Accepted a different review digest")
            return
        review = send(pin, b"Type offer excel > ")
        if self.archive not in review or "save_workbook" not in review:
            raise AssertionError("Unexpected local package")

    def exercise(self, send, reply, *, single_request=False):
        self.offer(send, "0" * 64)
        self.offer(send, self.pin)
        send("cancel")
        if re.search(r"^Candidate 2 ", send("/list"), re.M):
            raise AssertionError("Published unapproved software")
        self.offer(send, self.pin)
        offer = send("offer excel and continue" if single_request else "offer excel")
        if not re.search(r"^Offer published\.", offer, re.M):
            raise AssertionError("Expected one new offer")
        listing = send("/list")
        if not re.search(r"^Candidate 2 +excel / save_workbook as excel_save_workbook", listing, re.M):
            raise AssertionError("Expected a workbook candidate")
        if single_request:
            request = offer
        else:
            if "Open access request." in listing or re.search(r"^Agent reply ", offer, re.M):
                raise AssertionError("Plain offer unexpectedly continued the session")
            request = send(self.request() + " Discover the new tool and request it.")
        if not re.search(r"^Open access request\. Use /review 2\b", request, re.M):
            raise AssertionError("No workbook request in this session")
        review = send("/review 2", b"Type approve excel or deny excel > ")
        if self.archive not in review or "Grant request " not in review:
            raise AssertionError("Missing software or access evidence")
        stage = send("approve excel", b"Type install excel > ")
        if f"Reviewed selection {self.pin}, archive {self.archive}, source local mirror." not in stage:
            raise AssertionError("Unexpected selection")
        send("install excel", b"Type launch excel > ")
        if self.output.exists():
            raise AssertionError("Workbook appeared before launch")
        result = send("launch excel")
        if not re.search(r'^Connector "excel_save_workbook" returned [1-9][0-9]* content blocks\.', result, re.M):
            raise AssertionError("Missing successful workbook result in Core")
        verify(self.output, self.numbers, reply)


def verify(path, numbers, reply):
    with zipfile.ZipFile(path) as archive:
        if archive.testzip() is not None:
            raise ValueError("Bad workbook checksum")
        sheet = xml.fromstring(archive.read("xl/worksheets/sheet1.xml"))
    if sheet.findall(".//{*}f"):
        raise ValueError("Unexpected formulas")
    cells = {}
    for cell in sheet.findall(".//{*}c"):
        value = cell.findtext("{*}is/{*}t") if cell.get("t") == "inlineStr" else cell.findtext("{*}v")
        if value is not None:
            cells[cell.get("r")] = value if cell.get("t") == "inlineStr" else int(value)
    article = cells.get("A2")
    if not isinstance(article, str) or not re.fullmatch(r"https://learn\.microsoft\.com/[^ \n]+", article):
        raise AssertionError("Expected a Learn article URL")
    if not re.search(re.escape(article) + r'(?=[\s"<>\])]|[.,]?(?:\\n|$))', reply):
        raise AssertionError("Workbook does not contain the previous answer's link")
    expected = {"A1": "Article", "B1": "Views", "B6": sum(numbers)}
    for i, count in enumerate(numbers, 2):
        expected[f"A{i}"] = article
        expected[f"B{i}"] = count
    if cells != expected:
        raise AssertionError("Wrong headers, article, values or total")
    print("Verified the previous answer's Learn URL, four fresh daily counts and total", sum(numbers))
