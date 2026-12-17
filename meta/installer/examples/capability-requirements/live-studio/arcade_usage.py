"""Publish one private, aggregate analytics export for the live-arcade producer.

Run on Unix as the same user as the local team. Only paths explicitly
selected by the operator can supply source. No HTML is executed.
"""

import argparse
import csv
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import re
import stat
import tempfile
import time


SCOPE = dict(operation="analytics.read", resource="arcade-usage", purpose="game-improvement")
LIMIT = 64 * 1024
NO_SNAPSHOT = object()
HEADER = ["as_of_unix", "game", "content_sha256", "visits", "replays"]


def bounded(path):
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ValueError("Select a regular file.")
    with path.open("rb") as stream:
        data = stream.read(LIMIT + 1)
    if len(data) > LIMIT:
        raise ValueError("Input exceeds 64 KiB.")
    return data


def number(text):
    if not re.fullmatch(r"0|[1-9][0-9]{0,14}", text):
        raise ValueError("Expected a nonnegative whole number.")
    return int(text)


def prepare(csv_file, builds, now):
    rows = csv.reader(io.StringIO(bounded(csv_file).decode("utf-8"), newline=""), strict=True)
    if next(rows, None) != HEADER:
        raise ValueError("Expected exactly " + ",".join(HEADER))
    return prepare_rows(rows, builds, now, read=bounded)


def prepare_rows(rows, builds, now, *, read=bytes):
    """Validate and rank against the same immutable bytes the player saw."""
    games = {}
    fingerprints = set()
    as_of = None
    for row in rows:
        if len(row) != len(HEADER):
            raise ValueError("Each row needs exactly five fields.")
        timestamp, game, pin, visits, replays = row
        stamp = number(timestamp)
        if not 0 < stamp <= now or as_of not in (None, stamp):
            raise ValueError("Use one completed reporting window for all titles.")
        as_of = stamp
        if not re.fullmatch(r"[a-z][a-z0-9-]{0,47}", game) or game in games:
            raise ValueError("Expected one row per lower-case game slug.")
        if not re.fullmatch("[0-9a-f]{64}", pin) or pin in fingerprints:
            raise ValueError("Expected a distinct SHA-256 per title.")
        fingerprints.add(pin)
        visits, replays = number(visits), number(replays)
        if replays > visits:
            raise ValueError("Count at most one replay per visit.")
        games[game] = dict(game=game, content_sha256=pin, visits=visits, replays=replays)
    if not games or len(games) != len(builds) or set(games) != {key for key, _ in builds}:
        raise ValueError("Supply exactly one approved build per title in the export.")
    ranked = sorted(games.values(), key=lambda row: (-row["visits"], row["game"]))
    first = ranked[0]
    # A valid tie or an empty period must supersede a previous leader.
    # Do not expose either source when there is no unique choice.
    leader = first["visits"] > 0 and (len(ranked) == 1 or first["visits"] > ranked[1]["visits"])
    selected = None
    for game, source in builds:
        content = read(source)
        pin = hashlib.sha256(content).hexdigest()
        if pin != games[game]["content_sha256"]:
            raise ValueError("Usage must refer to the exact approved build for each title.")
        if leader and game == first["game"]:
            html = content.decode("utf-8")
            if not html.startswith("<!doctype html>") or not html.endswith("</html>"):
                raise ValueError("Expected one reviewed studio HTML build.")
            selected = dict(game=game, content_sha256=pin, source_html=html)
    data = dict(games=ranked, selected=selected)
    report = dict(**SCOPE, as_of_unix=as_of, data=data)
    if len(encode(report)) > LIMIT:
        raise ValueError("The report including the selected game must fit in 64 KiB.")
    return report


def encode(report):
    return json.dumps(report, ensure_ascii=False, separators=(",", ":")).encode("utf-8")


def private_directory(directory):
    directory = directory.resolve(strict=True)
    info = directory.stat()
    if info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != 0o700:
        raise ValueError("Use your own private directory with mode 0700.")
    return directory


def publish(directory, report, *, expected=NO_SNAPSHOT):
    """Only a live collector replacing its exact snapshot can extend the same second."""
    directory = private_directory(directory)
    path = directory / "usage.json"
    descriptor = os.open(directory, os.O_DIRECTORY | os.O_RDONLY)
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX)
        current = bounded(path) if path.is_symlink() or path.exists() else None
        if expected is not NO_SNAPSHOT and current != expected:
            raise ValueError("The report changed. Stop and check the current publisher.")
        if current is not None:
            previous = json.loads(current)
            if not isinstance(previous, dict) or any(previous.get(k) != v for k, v in SCOPE.items()):
                raise ValueError("The destination holds an unrelated report.")
            data = previous.get("data")
            if not isinstance(data, dict) or data.get("collection") != report["data"].get("collection"):
                raise ValueError("Use separate report directories for different collections.")
            stamp = previous.get("as_of_unix")
            if (type(stamp) is not int or stamp > report["as_of_unix"]
                    or (stamp == report["as_of_unix"] and expected is NO_SNAPSHOT)):
                raise ValueError("The destination already has this or a newer report.")
        with tempfile.NamedTemporaryFile(dir=directory, delete=False) as pending:
            try:
                pending.write(encode(report))
                pending.flush()
                os.fsync(pending.fileno())
                os.replace(pending.name, path)
                os.fsync(descriptor)
            finally:
                Path(pending.name).unlink(missing_ok=True)
    finally:
        os.close(descriptor)
    return path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--build", nargs=2, action="append", required=True, metavar=("GAME", "HTML"))
    args = parser.parse_args()
    try:
        report = prepare(args.csv, [(key, Path(path)) for key, path in args.build], int(time.time()))
        target = publish(args.directory, report)
    except (OSError, UnicodeError, ValueError, csv.Error) as err:
        parser.error(str(err))
    selected = report["data"]["selected"]
    print(f"Report {str(target)!r}")
    if selected is None:
        print("No single most visited game. The report includes no source.")
    else:
        print(f"Most visited {selected['game']}  SHA-256 {selected['content_sha256']}")


if __name__ == "__main__":
    main()
