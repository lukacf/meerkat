"""Run with Forge's Python and the compiled meerkat-colony host on Unix."""
import hashlib
import http.server
import json
import os
import select
import signal
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time

from acceptance import CONFIG, Provider
from background_acceptance import send, terminal
from busy_acceptance import prompt
from forge_acceptance import FORGE, operator_environment
from release_acceptance import HTML, REVIEW, publication_prompt, session
from daily_acceptance import DAILY, RUNS, SCHEDULES, review_prompt
from service_acceptance import SERVICE, service
from replay_acceptance import completed
from report_acceptance import read_result

STUDIO = FORGE / "examples/capability-requirements/live-studio"
SUN = """<!doctype html>
<html lang="en"><meta charset="utf-8"><title>Sun Garden</title>
<h1>Sun Garden</h1><p>What helps the seed sprout?</p>
<details><summary>Sand</summary>Try again.</details>
<details><summary>Water</summary>A green shoot!</details>
</html>"""
GAMES = {"moon": HTML, "garden": SUN}
REVIEW_LINE = (STUDIO / "review.txt").read_text(encoding="ascii").strip()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def exercise(binary, root, model):
    sys.path.insert(0, str(FORGE))
    from launchkit.portable_team import export_team

    team = root / "arcade.team.json"
    team.write_bytes(export_team(json.loads((STUDIO / "blueprint.json").read_bytes())))
    assert "live-arcade " + digest(team.read_bytes()) == REVIEW_LINE
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=model.server_port))
    reports = root / "daily"
    reports.mkdir(mode=0o700)
    feed = reports / "usage.json"
    state = root / "state"
    model.calls, model.paths, model.reads, model.replies = [], [], {}, {}
    args = [binary, "open", team, "--meerkat-config", config, "--state-dir", state]
    with terminal(args, root) as child:
        def command(line):
            send(child, line)
            return prompt(child, 70)

        for answer in [REVIEW_LINE, "/report", "usage", str(feed), "3600", "live-arcade"]:
            send(child, answer)
        ready = prompt(child, 80)
        assert "Team ready." in ready and not model.calls, ready

        def deliver(run, html):
            target = state / "releases/studio-daily" / f"{digest(html.encode())}.html"
            assert not target.exists()
            send(child, f"/publish 1 {run} build")
            challenge, review = publication_prompt(child)
            assert review["workflow"]["run_id"] == run and not target.exists()
            assert "Delivered locally" in command("publish " + challenge)
            assert target.read_text() == html
            return target

        files = {}
        for game, html in GAMES.items():
            index = len(model.calls)
            model.replies[index] = html + "\n" + REVIEW
            model.replies[index + 1] = "Check the second choice on a narrow screen."
            run = completed(command, command("/run prototype"))
            files[game] = deliver(run, html)
        assert len(model.calls) == 4 and not feed.exists()
        print("Forge exported the studio. Two reviewed private builds were delivered.")

        # The older build leads first. Then the ranking changes while the
        # same two agents are still running. Read only this call's output.
        epoch = int(time.time()) - 10

        players = os.getenv("CONNECT_PLAYER_ARCADE") == "1"

        def play(winner, visits):
            launch = [sys.executable, "-B", STUDIO / "arcade.py", reports]
            for name, path in files.items():
                assert path.read_bytes() == GAMES[name].encode()
                launch.extend(["--build", name, path])
            with subprocess.Popen(launch, cwd=root, env=operator_environment(root),
                                  stdout=subprocess.PIPE, text=True) as kiosk:
                try:
                    assert select.select([kiosk.stdout], [], [], 10)[0], "Arcade failed to open"
                    address = kiosk.stdout.readline().strip()
                    assert address.startswith("http://127.0.0.1:")
                    data = dict(address=address, feed=str(feed), game=winner, visits=visits)
                    subprocess.run(["node", Path(__file__).with_name("arcade_browser.mjs").resolve()],
                                   input=json.dumps(data), text=True, check=True, timeout=40)
                finally:
                    kiosk.terminate()
                    kiosk.wait(timeout=10)

        def refresh(winner, counts, timestamp):
            if players:
                play(winner, 1 if counts == (1, 0) else 2)
                report = json.loads(feed.read_bytes())
                data = report["data"]
                assert data["selected"]["source_html"] == GAMES[winner]
                assert {row["game"]: (row["visits"], row["replays"]) for row in data["games"]} == {
                    game: (count, count) for game, count in zip(files, counts, strict=True)}
                return report
            epoch = timestamp
            csv = root / "visits.csv"
            rows = ["as_of_unix,game,content_sha256,visits,replays"]
            publish = [sys.executable, "-B", STUDIO / "arcade_usage.py", csv, reports]
            for (name, path), visits in zip(files.items(), counts, strict=True):
                rows.append(f"{epoch},{name},{path.stem},{visits},19")
                publish.extend(["--build", name, path])
            csv.write_text("\n".join(rows) + "\n")
            subprocess.run(publish, cwd=root, env=operator_environment(root), check=True, capture_output=True)
            report = json.loads(feed.read_bytes())
            assert report["data"]["selected"]["source_html"] == GAMES[winner]
            return report

        def next_revision(report, hint):
            index = len(model.calls)

            def revise(request):
                block, = json.loads(read_result(request, index))
                assert block["type"] == "input_text"
                current = json.loads(block["text"])
                assert current == report, current
                return current["data"]["selected"]["source_html"].replace(
                    "<h1>", f"<p>{hint}</p><h1>") + "\n" + REVIEW

            model.reads[index] = "usage"
            model.replies[index + 1] = revise
            model.replies[index + 2] = "Check that the new hint helps the first tap."
            return index

        rounds = [("moon", (1, 0)), ("garden", (1, 2))] if players else [("moon", (370, 90)), ("garden", (78, 349))]
        for offset, (winner, counts) in enumerate(rounds):
            report = refresh(winner, counts, epoch + offset)
            index = next_revision(report, "Tap one answer to check it.")
            improved = completed(command, command("/run improve"), "improve")
            producer, reply, tester = model.calls[index:]
            assert all(str(feed) not in json.dumps(turn) for turn in (producer, reply, tester))
            assert "usage" not in {tool["name"] for tool in tester["tools"]}
            assert "as_of_unix" not in json.dumps(tester["input"])
            expected = GAMES[winner].replace("<h1>", "<p>Tap one answer to check it.</p><h1>")
            assert "Tap one answer to check it." in json.dumps(tester["input"])
            deliver(improved, expected)
            assert all(path.read_text() == GAMES[name] for name, path in files.items())
            print(f"Revised {winner} from the matching source after {counts} visits. Both originals remain intact.")
        assert len(model.calls) == 10
        unattended = os.getenv("CONNECT_LIVE_STUDIO_SERVICE") == "1"
        if unattended:
            profile = root / "service.json"
            due = (int(time.time() + 60) // 60 + 1) * 60
            clock = time.strftime("%H:%M", time.gmtime(due))
            send(child, f"/daily {clock} UTC improve")
            review, answer = review_prompt(child, DAILY)
            assert answer and "improve" in review and clock in review
            command(answer)
            schedule, = SCHEDULES.findall(command("/schedules"))
            send(child, f"/service {profile}")
            review, answer = review_prompt(child, SERVICE)
            assert answer and not profile.exists()
            command(answer)
            print(f"Approved an unattended improvement at {clock} UTC.", flush=True)
        send(child, "/quit")
        assert child.wait(timeout=45) == 0

    if unattended:
        releases = set((state / "releases").rglob("*.html"))
        assert len(releases) == 4
        model.proceed = threading.Event()
        with service([binary, "serve", profile, digest(profile.read_bytes())], root, model) as host:
            # Change the ranking *after* the service is ready.
            report = refresh("moon", (3, 2) if players else (400, 240), int(time.time()))
            hint = "Find the moon parcel."
            index = next_revision(report, hint)
            assert time.time() < due and index == 10
            while len(model.calls) < index + 3:
                assert host.poll() is None and time.time() < due + 100
                if time.time() < due - 1:
                    assert len(model.calls) == index
                time.sleep(0.15)
            host.send_signal(signal.SIGTERM)
        assert len(model.calls) == 13 and hint in json.dumps(model.calls[-1]["input"])
        assert set((state / "releases").rglob("*.html")) == releases
        with session(binary, root, team, REVIEW_LINE) as (command, _, _):
            listing = command("/schedules")
            assert SCHEDULES.findall(listing) == [schedule]
            run, = RUNS.findall(listing)
            proposal = command(f"/status {run} build")
            assert "Moon Post" in proposal and hint in proposal and "Sun Garden" not in proposal
            assert len(model.calls) == 13
            print(f"Unattended run {run} used the updated report and left the new revision for review.")


if __name__ == "__main__":
    if not __debug__ or os.name != "posix" or len(sys.argv) != 2:
        raise SystemExit("Run with Forge Python -B studio_service_fixture.py PATH_TO_MEERKAT_COLONY on Unix.")
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), Provider) as server:
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            exercise(Path(sys.argv[1]).resolve(), Path(tmp).resolve(), server)
        finally:
            server.shutdown()
            worker.join()
