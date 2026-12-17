"""The local Forge studio consumes only scoped, aggregate usage evidence."""

import hashlib
import importlib.util
import json
import os
from pathlib import Path

import pytest

from launchkit.portable_team import export_team

STUDIO = Path(__file__).resolve().parents[1] / "examples/capability-requirements/live-studio"


def test_live_studio_export():
    doc = json.loads((STUDIO / "blueprint.json").read_bytes())
    payload = export_team(doc)
    assert hashlib.sha256(payload).hexdigest() == "3baf8ba046703de919eba265165c414ee93e25049e0ce8c50d0bde873bd82b8f"
    team = json.loads(payload)
    assert team["entrypoint"] == "producer:main"
    required, = team["requirements"]["needs"]
    assert required == dict(member="producer:main", role="service_connector", operation="analytics.read",
                            resource="arcade-usage", purpose="game-improvement", effect="read")
    publication, = team["requirements"]["may_request"]
    assert publication["review"] == "operator" and publication["operation"] == "build.publish"
    assert [flow["id"] for flow in doc["flows"]] == ["prototype", "improve"]
    assert "source_html" in doc["flows"][1]["steps"][0]["prompt"]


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
