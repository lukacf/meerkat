"""Verify a live session can discover and install a local writer between tasks."""
import hashlib
import itertools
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
# Reviewed independently of the operator's runtime and destination.
WRITER_PINS = json.loads(Path(__file__).with_name("writer-pins.json").read_bytes())
BUILTIN_ARCHIVE = WRITER_PINS["plain"]
CHECKED_ARCHIVE = WRITER_PINS["checked"]
DIRECTORY = b"Private directory for a new report.xlsx > "
RUNTIME = b"Trusted Node executable (absolute path) or cancel > "
CONFIRM_NODE = b"Type use node > "


def choose_runtime(send, node, output):
    """Choose a trusted local runtime without publishing a tool or making a model turn."""
    from agent_terminal import CONNECT

    def step(line, expected=CONNECT):
        screen = send(line, (CONNECT, RUNTIME, CONFIRM_NODE, DIRECTORY, b"Setup number or cancel > "))
        if not screen.endswith(expected.decode()):
            raise AssertionError(f"Expected {expected!r} during runtime review")
        selected = re.search(r"^Node selected for this session\.\r?$", screen, re.M)
        if bool(selected) != (expected == DIRECTORY):
            raise AssertionError("Unexpected Node selection outcome")
        if output.exists() or re.search(r"^(Candidate 2 |Offer published\.|Open access request\.|"
                                        r"Grant request |Connector |Agent reply |Model usage )", screen, re.M):
            raise AssertionError("Runtime selection affected the task or granted access")
        return screen

    def begin():
        menu = step("/setup", b"Setup number or cancel > ")
        # Use only a current host-issued number for the built-in writer.
        choice = re.search(r'^Setup ([1-9][0-9]*)   Built-in Excel writer · "(?i:meerkat)" via "save_workbook" for ',
                           menu, re.M)
        if not choice:
            raise AssertionError("No built-in Excel setup choice")
        step(choice[1], RUNTIME)

    def review():
        begin()
        confirmation = step(str(node), CONFIRM_NODE)
        displayed = json.dumps(str(node), ensure_ascii=False)
        if not re.search(r"^Use " + re.escape(displayed) + r" for local packages in this session\.", confirmation, re.M):
            raise AssertionError("Unexpected Node path presented for confirmation")

    if not str(node).isprintable():
        raise ValueError("Choose a printable Node executable path")
    # The terminal runs in the temporary root. Even a relative path to
    # the actual trusted executable must be refused before confirmation.
    for rejected in ("cancel", os.path.relpath(node, output.parents[2])):
        begin()
        if not re.search(r"^Setup stopped\.", step(rejected), re.M):
            raise AssertionError("Expected Node selection to stop")
        step("/list")
    review()
    if not re.search(r'^Setup stopped\. "Cancelled"', step("use nod"), re.M):
        raise AssertionError("Expected cancellation after mistyped approval")
    step("/list")
    review()
    step("use node", DIRECTORY)
    print("Checked Node selection, cancellation and refusal before the workbook offer.", flush=True)


class Report:
    def __init__(self, root, args, *, builtin=False, choose_node=False):
        node = os.environ.get("CONNECT_FIXTURE_NODE") or shutil.which("node")
        if not node:
            raise SystemExit("Set CONNECT_FIXTURE_NODE to a trusted Node 22.2+ executable")
        folder = root / "writer"
        node = Path(node).resolve(strict=True)
        if choose_node and not builtin:
            raise ValueError("Runtime selection requires the built-in Excel writer")
        self.pending_node = node if choose_node else None
        if not choose_node:
            args.extend(["--node", node])
        self.numbers = secrets.SystemRandom().sample(range(1000, 100000), 4)
        self.output = folder / "output/report.xlsx"
        self.builtin = builtin
        self.source = None
        if builtin:
            self.output.parent.mkdir(parents=True, mode=0o700)
            self.archive = BUILTIN_ARCHIVE
            return
        subprocess.run([sys.executable, "-I", "-B", BUILDER, folder], check=True, timeout=20)
        self.recipe = folder / "excel.json"
        data = self.recipe.read_bytes()
        self.pin = hashlib.sha256(data).hexdigest()
        self.archive = json.loads(data)["archive_digest"]
        args.extend(["--mirror", folder / "mirror"])

    def request(self):
        return ("Create an Excel workbook with two columns, Article and Views. "
                "Use that exact Microsoft Learn URL as plain text in Article for every row. "
                "Here are four public example daily view counts in order: "
                + ", ".join(map(str, self.numbers)) +
                ". Put one number per row and include a final row summing Views. "
                "Use the writer's built-in totals.")

    def require_source(self, digest):
        if not self.builtin or not re.fullmatch("[0-9a-f]{64}", digest):
            raise ValueError("Expected a public text receipt for the built-in writer")
        self.source = digest
        self.archive = CHECKED_ARCHIVE

    def offer(self, send, *, wrong_pin=False):
        if self.builtin:
            if self.pending_node is not None:
                choose_runtime(send, self.pending_node, self.output)
                self.pending_node = None
            else:
                # An existing --node or previous selection lasts through offer cancellation.
                prompt = send("/workbook", (DIRECTORY, RUNTIME))
                if not prompt.endswith(DIRECTORY.decode()):
                    raise AssertionError("Unexpected second runtime review")
            if self.source:
                confirmation = "verify " + self.source
                send("/verify", f"Type {confirmation} > ".encode())
                if wrong_pin:
                    other = "0" * 64 if self.source != "0" * 64 else "1" * 64
                    if "Cancelled" not in send("verify " + other) or self.output.exists():
                        raise AssertionError("Accepted a different public text digest")
                    return
                send(confirmation, DIRECTORY)
            review = send(str(self.output.parent), b"Type offer excel > ")
            if self.source and (f'"source_sha256": "{self.source}"' not in review or
                                '"source_file": "' not in review):
                raise AssertionError("Missing the selected public source pin")
            if not all(text in review for text in (self.archive, "save_workbook", str(self.output.parent))):
                raise AssertionError("Unexpected built-in writer or output")
            return
        send("/offer", b"Reviewed recipe path > ")
        send(str(self.recipe), b"Approved recipe SHA-256 > ")
        if wrong_pin:
            if "Offer stopped." not in send("0" * 64):
                raise AssertionError("Accepted a different review digest")
            return
        review = send(self.pin, b"Type offer excel > ")
        if self.archive not in review or "save_workbook" not in review:
            raise AssertionError("Unexpected local package")

    def exercise(self, send, reply, *, single_request=False):
        self.install_and_write(send, single_request=single_request)
        verify(self.output, self.numbers, reply)

    def install_and_write(self, send, *, single_request):
        if not self.builtin or self.source:
            self.offer(send, wrong_pin=True)
        self.offer(send)
        send("cancel")
        if re.search(r"^Candidate 2 ", send("/list"), re.M):
            raise AssertionError("Published unapproved software")
        self.offer(send)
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
        if self.archive not in review or "Grant request " not in review or str(self.output.parent) not in review:
            raise AssertionError("Missing software or access evidence")
        stage = send("approve excel", b"Type install excel > ")
        pin = r"[a-f0-9]{64}" if self.builtin else self.pin
        source = "built-in package" if self.builtin else "local mirror"
        if not re.search(rf"^Reviewed selection {pin}, archive {self.archive}, source {source}\.", stage, re.M):
            raise AssertionError("Unexpected selection")
        print("Reviewed Excel writer from", source, flush=True)
        send("install excel", b"Type launch excel > ")
        if self.output.exists():
            raise AssertionError("Workbook appeared before launch")
        result = send("launch excel")
        if not re.search(r'^Connector "excel_save_workbook" returned [1-9][0-9]* content blocks\.', result, re.M):
            raise AssertionError("Missing successful workbook result in Core")
        return result


def mentions_article(reply, article):
    # The terminal quotes the reply and escapes newlines. Allow plain links,
    # Markdown links and paired emphasis. Keep URL suffixes significant.
    return re.search(
        r'(?:^|[\s"(<\[]|\\[nrt])'
        r'(?P<wrap>\*{1,3}|`{1,3}|_{1,2}|\\")?' + re.escape(article)
        + r'(?(wrap)(?P=wrap))(?=[>\])]|[.,]?(?:[\s"]|\\[nrt]|$))', reply
    ) is not None


def mismatch(reply, article):
    # Keep model text private. Classify adjacent characters without logging them.
    before, found, after = reply.partition(article)
    if not found:
        return "different URL"
    if after.startswith(("#", "?", "/")):
        return "URL continues with a fragment, query or path"

    def boundary(char):
        if not char or char.isspace():
            return "space or end"
        if char.isalnum():
            return "letter or digit"
        if char in "*_`":
            return "Markdown"
        if char in '\\"':
            return "escape or quote"
        return "punctuation"

    return f"ambiguous URL boundary ({boundary(before[-1:])}, {boundary(after[:1])})"


def workbook_cells(path):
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
    return cells


def verify_departures(cells, digest):
    expected = {f"{col}1": name for col, name in zip("ABCD", ("Time", "Destination", "Source", "Heading"))}
    heading = cells.get("D2")
    if not isinstance(heading, str) or not re.fullmatch(r"Departures from Bern, [^\n]+:", heading):
        raise AssertionError("Missing the original Bern board heading")
    # The live service can return more departures than its requested limit.
    # The paired Core digest fixes the complete ordered result independently.
    count = sum(key.startswith("C") and key != "C1" for key in cells)
    if not 4 <= count <= 1000:
        raise AssertionError("Expected at least four departures within the workbook limit")
    original = [heading]
    for row in range(2, count + 2):
        source = cells.get(f"C{row}")
        if not isinstance(source, str):
            raise AssertionError("Missing a source line")
        match = re.fullmatch(r"- (\d\d:\d\d) .+? to (.+) \([^()]+\)(?: · .*|, .*|)", source)
        if not match:
            raise AssertionError("Expected a board time and destination with carrier")
        expected.update({f"A{row}": match[1], f"B{row}": match[2],
                         f"C{row}": source, f"D{row}": heading})
        original.append(source)
    if cells != expected:
        columns = sorted({key[0] for key in cells.keys() | expected.keys()
                          if cells.get(key) != expected.get(key)})
        raise AssertionError(f"Workbook differs from the printed departures in columns {columns}")

    def matches(lines):
        return hashlib.sha256("\n".join(lines).encode()).hexdigest() == digest

    if not matches(original):
        # Bound this diagnostic to 24 permutations, regardless of response size.
        if count == 4 and any(matches((heading, *rows)) for rows in itertools.permutations(original[1:])):
            raise AssertionError("Workbook changed the order of the four departures")
        raise AssertionError("Workbook did not preserve the Core result byte for byte")
    return count


def verify(path, numbers, reply):
    cells = workbook_cells(path)
    article = cells.get("A2")
    if not isinstance(article, str) or not re.fullmatch(r"https://learn\.microsoft\.com/[^ \n]+", article):
        raise AssertionError("Expected a Learn article URL")
    if not mentions_article(reply, article):
        reason = mismatch(reply, article)
        raise AssertionError(f"Workbook does not contain the previous answer's link ({reason})")
    expected = {"A1": "Article", "B1": "Views", "B6": sum(numbers)}
    for i, count in enumerate(numbers, 2):
        expected[f"A{i}"] = article
        expected[f"B{i}"] = count
    if cells != expected:
        raise AssertionError("Wrong headers, article, values or total")
    print("Verified the previous answer's Learn URL, four fresh daily counts and total", sum(numbers))
