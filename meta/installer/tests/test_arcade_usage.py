"""The local Forge studio consumes only scoped, aggregate usage evidence."""

import hashlib
import importlib.util
import json
import os
import sys
from pathlib import Path

import pytest

from launchkit.portable_team import export_team

STUDIO = Path(__file__).resolve().parents[1] / "examples/capability-requirements/live-studio"


def test_live_studio_export():
    doc = json.loads((STUDIO / "blueprint.json").read_bytes())
    payload = export_team(doc)
    team = json.loads(payload)
    review = f"{team['requirements']['project']} {hashlib.sha256(payload).hexdigest()}\n"
    assert (STUDIO / "review.txt").read_bytes() == review.encode("ascii")
    assert team["entrypoint"] == "producer:main"
    required, = team["requirements"]["needs"]
    assert required == dict(member="producer:main", role="service_connector", operation="analytics.read",
                            resource="arcade-usage", purpose="game-improvement", effect="read")
    publication, = team["requirements"]["may_request"]
    assert publication["review"] == "operator" and publication["operation"] == "build.publish"
    assert [flow["id"] for flow in doc["flows"]] == ["prototype", "improve"]
    prototype, improve = doc["flows"]
    for key in ("private_revision.source_html", "private_revision.feedback"):
        assert key in prototype["steps"][0]["prompt"]
    assert "private_revision" in prototype["steps"][1]["prompt"]
    assert "source_html" in improve["steps"][0]["prompt"] and "private_revision" not in improve["steps"][0]["prompt"]


@pytest.fixture
def publisher(tmp_path):
    if os.name != "posix":
        pytest.skip("The report publisher uses a private Unix directory.")
    spec = importlib.util.spec_from_file_location("arcade_usage", STUDIO / "arcade_usage.py")
    usage = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(usage)
    builds = []
    rows = [",".join(usage.HEADER)]
    for slug, count in [("seeds", 87), ("moon", 129)]:
        path = tmp_path / f"{slug}.html"
        path.write_text(f"<!doctype html><html>{slug} source</html>")
        pin = hashlib.sha256(path.read_bytes()).hexdigest()
        rows.append(f"1234,{slug},{pin},{count},16")
        builds.append((slug, path))
    data = tmp_path / "counts.csv"
    data.write_text("\n".join(rows))
    return usage, data, builds


def test_latest_report_contains_only_the_most_visited_source(publisher, tmp_path):
    usage, data, builds = publisher
    report = usage.prepare(data, builds, 1235)
    assert report["data"]["selected"]["source_html"] == builds[1][1].read_text()
    assert "seeds source" not in json.dumps(report)
    output = usage.publish(tmp_path, report)
    assert output.stat().st_mode & 0o777 == 0o600
    original = output.read_bytes()
    for timestamp in (1233, 1234):
        with pytest.raises(ValueError, match="newer"):
            usage.publish(tmp_path, dict(report, as_of_unix=timestamp))
        assert output.read_bytes() == original
    data.write_text(data.read_text().replace("1234,", "1235,").replace(",87,", ",201,"))
    updated = usage.prepare(data, builds, 1235)
    usage.publish(tmp_path, updated)
    assert json.loads(output.read_bytes())["data"]["selected"]["game"] == "seeds"
    data.write_text(data.read_text().replace("1235,", "1236,"))
    builds[0][1].write_text("changed")
    with pytest.raises(ValueError, match="exact approved build"):
        usage.prepare(data, builds, 1236)
    assert json.loads(output.read_bytes()) == updated


@pytest.mark.parametrize(("old", "new"), [
    ("1234,seeds", "1235,seeds"), ("1234,", "1250,"),
    (",87,", ",0,"), (",87,", ",-1,"), (",87,", ",1e6,"),
    ("visits,replays", "visits,replays,person"), ("seeds", "moon"),
    ("seeds", "../other"), ("moon", "unknown"), ("129,16", "129,130"),
])
def test_refuse_ambiguous_rankings_or_invalid_data(publisher, old, new):
    usage, data, builds = publisher
    data.write_text(data.read_text().replace(old, new))
    with pytest.raises(ValueError):
        usage.prepare(data, builds, 1235)


def test_new_tied_counts_supersede_the_earlier_selection(publisher, tmp_path):
    usage, data, builds = publisher
    path = usage.publish(tmp_path, usage.prepare(data, builds, 1235))
    data.write_text(data.read_text().replace("1234,", "1235,").replace(",87,", ",129,"))
    usage.publish(tmp_path, usage.prepare(data, builds, 1235))
    result = json.loads(path.read_bytes())
    assert result["as_of_unix"] == 1235 and result["data"]["selected"] is None
    assert "source_html" not in path.read_text()


@pytest.fixture
def kiosk(publisher, monkeypatch):
    usage, _, builds = publisher
    monkeypatch.setitem(sys.modules, "arcade_usage", usage)
    spec = importlib.util.spec_from_file_location("arcade", STUDIO / "arcade.py")
    arcade = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(arcade)
    files = []
    for slug, path in builds:
        pin = hashlib.sha256(path.read_bytes()).hexdigest()
        files.append((slug, path.rename(path.with_name(pin + ".html"))))
    return arcade, files


def test_arcade_follows_player_choices_without_recording_players(kiosk, tmp_path, monkeypatch):
    arcade, builds = kiosk
    monkeypatch.setattr(arcade.time, "time", lambda: 1234)
    screen = arcade.Arcade(tmp_path, builds)
    path = tmp_path / "usage.json"
    assert not path.exists()
    first = dict(game="seeds", action="visit", next=screen.next)
    content = builds[0][1].read_text()
    builds[0][1].write_text("replaced after startup")
    assert screen.choose(first)["html"] == content
    for invalid in (first, dict(game="moon", action="replay", next=screen.next),
                    dict(first, next=screen.next, player="id")):
        with pytest.raises(ValueError):
            screen.choose(invalid)
    replay = dict(game="seeds", action="replay", next=screen.next)
    assert screen.choose(replay)["html"] == content
    with pytest.raises(ValueError):
        screen.choose(dict(replay, next=screen.next))
    report = json.loads(path.read_bytes())
    assert report["as_of_unix"] == 1234
    assert report["data"]["selected"]["source_html"] == content
    assert report["data"]["games"][0] == dict(game="seeds", content_sha256=builds[0][1].stem,
                                              visits=1, replays=1)
    screen.choose(dict(game="moon", action="visit", next=screen.next))
    assert json.loads(path.read_bytes())["data"]["selected"] is None
    with pytest.raises(ValueError, match="filename"):
        arcade.Arcade(tmp_path, builds)
    builds[0][1].write_text(content)
    before = path.read_bytes()
    monkeypatch.setattr(arcade.time, "time", lambda: 2000)
    reopened = arcade.Arcade(tmp_path, builds)
    assert path.read_bytes() == before
    assert reopened.counts == {"seeds": (1, 1), "moon": (1, 0)}
    reopened.choose(dict(game="moon", action="visit", next=reopened.next))
    assert json.loads(path.read_bytes())["data"]["selected"]["game"] == "moon"
    with pytest.raises(ValueError, match="changed"):
        screen.choose(dict(game="seeds", action="visit", next=screen.next))
    assert json.loads(path.read_bytes())["data"]["selected"]["game"] == "moon"


def test_only_one_request_advances_a_turn(kiosk, tmp_path):
    from concurrent.futures import ThreadPoolExecutor
    arcade, builds = kiosk
    screen = arcade.Arcade(tmp_path, builds)
    visit = dict(game="moon", action="visit", next=screen.next)

    def attempt(_):
        try:
            screen.choose(visit)
            return True
        except ValueError:
            return False

    with ThreadPoolExecutor(max_workers=4) as workers:
        assert sum(workers.map(attempt, range(8))) == 1
    assert arcade.Arcade(tmp_path, builds).counts["moon"] == (1, 0)


def test_arcade_refuses_to_mix_lineups_and_analytics_sources(kiosk, tmp_path):
    arcade, builds = kiosk
    screen = arcade.Arcade(tmp_path, builds)
    screen.choose(dict(game="moon", action="visit", next=screen.next))
    with pytest.raises(ValueError, match="hyphen"):
        arcade.Arcade(tmp_path, [("moon-", builds[0][1]), builds[1]])
    with pytest.raises(ValueError, match="Resume"):
        arcade.Arcade(tmp_path, [("other", builds[0][1]), builds[1]])
    path = tmp_path / "usage.json"
    original = path.read_bytes()
    report = json.loads(original)
    del report["data"]["collection"]
    with pytest.raises(ValueError, match="separate report directories"):
        arcade.usage.publish(tmp_path, dict(report, as_of_unix=report["as_of_unix"] + 1))
    assert path.read_bytes() == original
    path.write_bytes(arcade.usage.encode(report))
    with pytest.raises(ValueError, match="Resume"):
        arcade.Arcade(tmp_path, builds)
