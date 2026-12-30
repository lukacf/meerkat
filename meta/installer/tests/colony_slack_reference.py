"""Independent oracle for the opt-in Slack qualification. No network or model calls."""

from collections import Counter
from dataclasses import dataclass
from datetime import datetime, timezone
from decimal import Decimal
import json
from pathlib import Path
import re
from xml.etree import ElementTree as ET
from zipfile import ZipFile


class Mismatch(ValueError):
    """Use only fixed diagnostics or counts. Message contents must stay private."""


def require(condition, reason):
    if not condition:
        raise Mismatch(reason)


def unique_fields(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "duplicate JSON field")
    return obj


def read_json(path):
    require(path.is_file() and not path.is_symlink() and path.stat().st_size <= 16 * 1024**2,
            "expected a regular reference file under 16 MiB")
    return json.loads(path.read_bytes(), object_pairs_hook=unique_fields)


@dataclass(frozen=True)
class Reference:
    workspace: str
    channel: str
    messages: list[dict[str, str]]
    replies: int
    rows: list[tuple[str, str, Decimal]]
    method: str


def daily_records(folder, dates):
    require(type(dates) is list and len(set(dates)) == len(dates) and
            {d + ".json" for d in dates} == {p.name for p in folder.iterdir()} - {"channel.json"},
            "reference day inventory differs")
    for day in dates:
        require(re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", day),
                "supply only channel metadata and daily message files")
        records = read_json(folder / (day + ".json"))
        require(type(records) is list, "expected daily Slack message arrays")
        yield from records


def transcribed_records(messages):
    require(type(messages) is list and len(messages) <= 1000, "expected an array of messages")
    for item in messages:
        require(set(item) in ({"id", "text"}, {"id", "text", "thread_ts"}) and
                ("thread_ts" not in item or item["thread_ts"] != item["id"]),
                "expected id, text and a parent timestamp only for replies")
        row = {"type": "message", "ts": item["id"], "text": item["text"]}
        if "thread_ts" in item:
            row["thread_ts"] = item["thread_ts"]
        yield row


def reference(folder: Path):
    """Read one isolated export directory. Never traverse a workspace archive."""
    require(folder.is_dir() and not folder.is_symlink(), "use an isolated channel folder")
    manual = (folder / "reference.json").exists()
    if manual:
        require({p.name for p in folder.iterdir()} == {"reference.json"}, "ambiguous reference sources")
        info = read_json(folder / "reference.json")
        records = transcribed_records(info.pop("messages"))
    else:
        info = read_json(folder / "channel.json")
        records = daily_records(folder, info.pop("dates"))
    require(set(info) == {"workspace", "channel", "complete", "message_count", "frozen_at"} and
            info["complete"] is True and type(info["message_count"]) is int and
            1 <= info["message_count"] <= 1000 and
            re.fullmatch(r"T[A-Z0-9]+", info["workspace"]) and
            re.fullmatch(r"C[A-Z0-9]+", info["channel"]), "check channel metadata and coverage")
    cutoff = datetime.strptime(info["frozen_at"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
    require(cutoff <= datetime.now(timezone.utc), "reference cutoff in future")
    messages = {}
    parents = Counter()
    expected = {}
    for row in records:
        require(row.get("type") == "message" and not row.get("hidden") and
                row.get("subtype") not in ("message_deleted", "message_changed", "tombstone") and
                row.get("channel_id", info["channel"]) == info["channel"] and
                row.get("channel", info["channel"]) == info["channel"],
                "ambiguous message or wrong channel in reference")
        key, text = row["ts"], row["text"]
        require(re.fullmatch(r"[0-9]{10}\.[0-9]{6}", key) and key not in messages and
                isinstance(text, str), "missing, malformed or repeated timestamp or non-text message")
        require(Decimal(key) < int(cutoff.timestamp()), "message after reference cutoff")
        require(len(messages) < info["message_count"], "more messages than recorded")
        messages[key] = {"id": key, "text": text}
        parent = row.get("thread_ts", key)
        count = row.get("reply_count", 0)
        require(type(count) is int and count >= 0, "invalid thread size")
        if parent != key:
            require(parent < key and count == 0, "invalid reply parent")
            messages[key]["thread_ts"] = parent
            parents[parent] += 1
        elif count:
            expected[key] = count
    if manual:
        require(all(key in messages and "thread_ts" not in messages[key] for key in parents),
                "missing top-level thread parent")
    else:
        require(parents == expected, "thread count differs")
    require(len(messages) == info["message_count"], "reference count differs")
    ordered = [messages[key] for key in sorted(messages)]
    return Reference(info["workspace"], info["channel"], ordered, sum(parents.values()), number_rows(ordered),
                     "transcribed" if manual else "export")


def number_rows(messages):
    # Parse original text, never the timestamp, rendered cells or member's numbers.
    rows = []
    for entry in messages:
        text = entry["text"]
        require(len(text.encode("utf-16-le")) <= 8192, "message exceeds 4096 UTF-16 code units")
        require(not re.search(r"[−﹣－]\s*[0-9]|(?<![0-9])\.[0-9]|[0-9][Ee][+-]?[0-9]", text)
                and all(c.isascii() or not c.isdecimal() for c in text), "unsupported number notation")
        for word in re.findall(r"[+-]?[0-9]+(?:\.[0-9]+)?", text):
            value = Decimal(word)
            places = len(word.partition(".")[2].rstrip("0"))
            require(places <= 6 and max(0, value.adjusted() + 1) + places <= 15,
                    "number exceeds workbook precision")
            rows.append((entry["id"], text, value))
            require(len(rows) <= 1000, "number count exceeds 1000")
    require(rows, "reference has no numbers")
    return rows


def compare_messages(source, actual):
    require(actual == source.messages, "incomplete, reordered or changed Slack messages")


def compare_workbook(source, path):
    """Verify the downloaded five-part Forge workbook without executing any cell."""
    sheet = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
    with ZipFile(path) as archive:
        parts = archive.infolist()
        require(len(parts) == 5 and {p.filename for p in parts} == {
            "[Content_Types].xml", "_rels/.rels", "xl/workbook.xml",
            "xl/_rels/workbook.xml.rels", "xl/worksheets/sheet1.xml"
        } and sum(p.file_size for p in parts) <= 8 * 1024**2 and archive.testzip() is None,
                "unexpected workbook contents")
        book = ET.fromstring(archive.read("xl/workbook.xml"))
        tabs = book.findall(f"{sheet}sheets/{sheet}sheet")
        require(len(tabs) == 1 and tabs[0].get("name") == "Report", "unexpected report sheet")
        table = ET.fromstring(archive.read("xl/worksheets/sheet1.xml"))
    require(not table.findall(f".//{sheet}f"), "formula in report")
    rows = table.findall(f"{sheet}sheetData/{sheet}row")
    expected = [("ID", "Original", "Value"), *source.rows]
    require(len(rows) == len(expected), "workbook row count differs")
    for i, (row, values) in enumerate(zip(rows, expected), 1):
        require(row.get("r") == str(i) and len(row) == 3, f"incorrect shape at row {i}")
        for column, cell, value in zip("ABC", row, values):
            error = f"incorrect value or cell type at {column}{i}"
            require(cell.tag == sheet + "c" and cell.get("r") == f"{column}{i}", error)
            if isinstance(value, Decimal):
                stored = cell.findtext(sheet + "v")
                require(cell.get("t", "n") == "n" and stored and Decimal(stored) == value, error)
            else:
                stored = cell.findtext(f"{sheet}is/{sheet}t")
                # Literal Excel escape sequences must themselves be escaped in XML.
                literal = re.sub(r"_(?=[xX][0-9a-fA-F]{4}_)", "_x005F_", value)
                require(cell.get("t") == "inlineStr" and stored == literal, error)


def compare_history(source, offer, receipt):
    details = offer["details"]
    scope = details["history"]
    result = receipt["slack_history"]
    require(details["operation"] == "slack_history" and
            result["review_id"] == offer["review_id"] and
            result["identity"] == details["read"]["identity"] and
            result["tool"] == details["read"]["tool"] and
            result["channel_id"] == scope["channel_id"] == source.channel,
            "history receipt does not match the review")
    require(result["complete"] is True and result.get("reason") == "exhausted",
            "host reported incomplete history")
    require(type(result["requests"]) is int and 1 <= result["requests"] <= scope["max_requests"]
            and len(result["messages"]) <= scope["max_messages"], "history limits violated")
    size = len(json.dumps(result["messages"], ensure_ascii=False, separators=(",", ":")).encode())
    require(size <= scope["max_bytes"], "history exceeds byte limit")
    compare_messages(source, result["messages"])
    return result["requests"]
