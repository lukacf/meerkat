"""Open reviewed studio builds on one private, supervised Unix computer."""

import argparse
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import secrets
import threading
import time

import arcade_usage as usage


class Arcade:
    """Keep one durable aggregate in usage.json. Never store individual events."""

    def __init__(self, directory, builds):
        self.directory = usage.private_directory(directory)
        self.lock = threading.Lock()
        self.next = secrets.token_hex(16)
        self.replayable = None
        if not 2 <= len(builds) <= 16:
            raise ValueError("Choose 2 to 16 games.")
        self.builds = []
        self.games = {}
        for game, path in builds:
            if game.endswith("-") or "--" in game:
                raise ValueError("Use one hyphen between words in game names.")
            content = usage.bounded(path)
            pin = hashlib.sha256(content).hexdigest()
            if path.name != f"{pin}.html":
                raise ValueError("Use the original SHA-256 filename from /publish.")
            self.builds.append((game, content))
            self.games[game] = pin
        now = int(time.time())
        # Preflight each possible leader, including space for large totals.
        for game in self.games:
            probe = {key: (10**15 - 2 + int(key == game), 10**15 - 2) for key in self.games}
            self.report(probe, now, now)
        self.counts = dict.fromkeys(self.games, (0, 0))
        self.snapshot = None
        path = self.directory / "usage.json"
        if path.exists() or path.is_symlink():
            raw = usage.bounded(path)
            try:
                old = json.loads(raw)
                stamp = old["as_of_unix"]
                counts = {row["game"]: (row["visits"], row["replays"]) for row in old["data"]["games"]}
                if usage.encode(self.report(counts, stamp, now)) != raw:
                    raise ValueError
            except (ValueError, KeyError, TypeError, RecursionError) as err:
                raise ValueError("Resume the same private arcade or use a new report directory.") from err
            self.snapshot, self.counts = raw, counts

    def report(self, counts, stamp, now):
        rows = [(str(stamp), game, pin, *map(str, counts[game])) for game, pin in self.games.items()]
        result = usage.prepare_rows(rows, self.builds, now)
        result["data"]["collection"] = "private-arcade-v1"
        if len(usage.encode(result)) > usage.LIMIT:
            raise ValueError("Choose smaller games to fit the report.")
        return result

    def choose(self, request):
        with self.lock:
            if not isinstance(request, dict) or set(request) != {"next", "game", "action"}:
                raise ValueError
            game, action = request["game"], request["action"]
            if request["next"] != self.next or not isinstance(game, str) or game not in self.games:
                raise ValueError
            visits, replays = self.counts[game]
            if action == "visit":
                visits += 1
            elif action == "replay" and game == self.replayable:
                replays += 1
            else:
                raise ValueError
            counts = {**self.counts, game: (visits, replays)}
            now = int(time.time())
            report = self.report(counts, now, now)
            usage.publish(self.directory, report, expected=self.snapshot)
            self.counts, self.snapshot = counts, usage.encode(report)
            self.replayable = game if action == "visit" else None
            self.next = secrets.token_hex(16)
            return dict(html=dict(self.builds)[game].decode("utf-8"), next=self.next)


POLICY = ("default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; "
          "img-src data:; media-src data:; font-src data:; frame-src about:; connect-src 'self'; "
          "base-uri 'none'; form-action 'none'; frame-ancestors 'none'")


class Screen(BaseHTTPRequestHandler):
    timeout = 5

    def log_message(self, *args):
        pass

    def reply(self, status, data=b"", mime="application/json"):
        self.send_response(status)
        self.send_header("Content-Type", mime + "; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("Content-Security-Policy", POLICY)
        self.send_header("X-Content-Type-Options", "nosniff")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.headers.get_all("Host") != [self.server.address] or self.path != self.server.screen:
            return self.reply(404)
        arcade = self.server.arcade
        lineup = usage.encode(dict(games=list(arcade.games), next=arcade.next))
        self.reply(200, self.server.template.replace(b"__LINEUP_JSON__", lineup), "text/html")

    def do_POST(self):
        if (self.path != "/visit" or self.headers.get_all("Host") != [self.server.address]
                or self.headers.get_all("Origin") != ["http://" + self.server.address]
                or self.headers.get_all("Content-Type") != ["application/json"]
                or "Transfer-Encoding" in self.headers):
            return self.reply(403)
        try:
            length, = self.headers.get_all("Content-Length", [])
            size = usage.number(length)
            if not 0 < size <= 256:
                raise ValueError
            request = json.loads(self.rfile.read(size))
            result = self.server.arcade.choose(request)
        except (ValueError, OSError):
            return self.reply(409)
        self.reply(200, usage.encode(result))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--build", nargs=2, action="append", required=True, metavar=("GAME", "HTML"))
    args = parser.parse_args()
    try:
        arcade = Arcade(args.directory, [(key, Path(path)) for key, path in args.build])
        with ThreadingHTTPServer(("127.0.0.1", 0), Screen) as server:
            server.arcade = arcade
            server.template = Path(__file__).with_name("arcade.html").read_bytes()
            server.address = f"127.0.0.1:{server.server_port}"
            server.screen = "/" + secrets.token_hex(16)
            print(f"http://{server.address}{server.screen}", flush=True)
            server.serve_forever()
    except KeyboardInterrupt:
        pass
    except (OSError, ValueError) as err:
        parser.error(str(err))


if __name__ == "__main__":
    main()
