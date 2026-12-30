"""Forge hands off the reviewed bytes without replacing earlier reviews."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys

import pytest

from launchkit import portable_distribution
from launchkit.portable_team import export_team

INSTALLER = Path(__file__).resolve().parents[1]
EXAMPLE = INSTALLER / "examples/capability-requirements/blueprint.json"


def run_cli(*args):
    return subprocess.run([sys.executable, "-m", "launchkit.portable_distribution", *args],
        cwd=INSTALLER, capture_output=True, timeout=20)


def test_export_and_independent_verification(tmp_path):
    expected = export_team(json.loads(EXAMPLE.read_bytes()))
    approved = hashlib.sha256(expected).hexdigest()
    team = tmp_path / "launch brief.json"
    result = run_cli("export", EXAMPLE, team)
    assert result.returncode == 0, result.stderr
    assert result.stdout.decode() == approved + "\n"
    assert team.read_bytes() == expected
    assert team.stat().st_mode & 0o077 == 0
    assert approved in EXAMPLE.with_name("distribution.md").read_text()

    check = run_cli("verify", team, "--sha256", approved)
    assert check.returncode == 0 and check.stdout == result.stdout
    team.write_bytes(expected.rstrip())
    changed = run_cli("verify", team, "--sha256", approved)
    assert changed.returncode and not changed.stdout and b"do not match" in changed.stderr


def test_existing_review_cannot_be_replaced(tmp_path):
    team = tmp_path / "team.json"
    team.write_bytes(b"earlier review")
    result = run_cli("export", EXAMPLE, team)
    assert result.returncode and not result.stdout and b"preserved" in result.stderr
    assert team.read_bytes() == b"earlier review"
    assert list(tmp_path.iterdir()) == [team]


def test_incomplete_or_invalid_exports_stay_unpublished(tmp_path, monkeypatch):
    plan = tmp_path / "plan.json"
    plan.write_text('{"requirements": {}, "requirements": {}}')
    team = tmp_path / "team.json"
    with pytest.raises(ValueError, match="Duplicate Blueprint"):
        portable_distribution.publish(plan, team)

    def interrupt(*args, **kwargs):
        assert not team.exists()
        raise InterruptedError

    monkeypatch.setattr(portable_distribution.os, "link", interrupt)
    with pytest.raises(InterruptedError):
        portable_distribution.publish(EXAMPLE, team)
    assert list(tmp_path.iterdir()) == [plan]


def test_verification_requires_exact_approval_and_regular_file(tmp_path):
    team = tmp_path / "team.json"
    approved = portable_distribution.publish(EXAMPLE, team)
    for wrong in ("", approved[:-1], approved.upper(), "0" * 64):
        with pytest.raises(ValueError, match="approved SHA-256"):
            portable_distribution.verify(team, wrong)
    link = tmp_path / "alias"
    link.symlink_to(team)
    with pytest.raises(OSError):
        portable_distribution.verify(link, approved)


def test_two_member_handoff_matches_the_meta_host_fixture(tmp_path):
    sample = EXAMPLE.parent / "team-of-two/blueprint.json"
    fixture = INSTALLER.parents[1] / "connect/crates/meerkat-connect/tests/fixtures/portable/paired.json"
    if not (INSTALLER.parents[1] / "connect/crates/meerkat-connect").is_dir():
        pytest.skip("Standalone Meta does not ship the Rust host fixtures.")
    destination = tmp_path / "paired.json"
    result = run_cli("export", sample, destination)
    assert result.returncode == 0, result.stderr
    assert destination.read_bytes() == fixture.read_bytes()
    expected = hashlib.sha256(fixture.read_bytes()).hexdigest()
    assert result.stdout.decode() == expected + "\n"
