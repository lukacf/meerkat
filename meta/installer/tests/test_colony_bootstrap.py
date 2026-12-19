"""First CLI use in a checkout, with inert pip, npm and server commands."""

import os
from pathlib import Path
import shutil
import subprocess
import sys

import pytest


INSTALLER = Path(__file__).resolve().parents[1]


@pytest.fixture
def checkout(tmp_path):
    root = tmp_path / "Forge source" / "installer"
    sdk = root.parent / "sdk/python"
    sdk.mkdir(parents=True)
    shutil.copyfile(INSTALLER.parent / "sdk/python/pyproject.toml", sdk / "pyproject.toml")
    (root / "web").mkdir(parents=True)
    (root / "web/package.json").touch()
    (root / "web/package-lock.json").touch()
    for name in ("meta-forge", "start.sh", "pyproject.toml"):
        shutil.copy(INSTALLER / name, root / name)
    (root / "launchkit").symlink_to(INSTALLER / "launchkit")
    # With site-packages disabled the only available SDK is this test double.
    (root / "meerkat_meta.py").write_text(
        "class Meta:\n    builder = classmethod(lambda cls: cls())\n    def gateway_init_timeout(self): pass\n")
    python = tmp_path / "python"
    python.write_text("""#!/bin/sh
set -eu
echo "$*" >> "$LOG"
case "$1:${2:-}" in
  -m:venv) mkdir -p "$3/bin"; cp "$0" "$3/bin/python"; exit 0 ;;
  -m:pip) if [ "$3" = install ] && [ "${FAIL_STEP:-}" = pip ]; then exit 17; fi; exit 0 ;;
  -m:uvicorn) exit 0 ;;
  -B:-P) if [ "${CAPTURE_CLI:-}" = yes ]; then exit 0; fi ;;
esac
exec "$REAL_PYTHON" -S -B "$@"
""")
    python.chmod(0o755)
    npm = tmp_path / "npm"
    npm.write_text('#!/bin/sh\necho "npm $*" >> "$LOG"\nif [ "${FAIL_STEP:-}" = npm ]; then exit 17; fi\n')
    npm.chmod(0o755)
    log = tmp_path / "calls"

    def run(*args, **settings):
        result = subprocess.run([str(root / args[0]), *args[1:]], cwd=tmp_path,
            env={"PATH": f"{tmp_path}:/usr/bin:/bin", "HOME": str(tmp_path), "LOG": str(log),
                 "REAL_PYTHON": sys.executable, "PYTHON_BIN": str(python), **settings},
            text=True, capture_output=True, timeout=20)
        return result, log.read_text().splitlines()

    return root, sdk, run


def test_first_use_prepares_the_checkout_and_continues_to_the_cli(checkout):
    root, _, run = checkout
    assert not (root / ".venv").exists()
    result, calls = run("meta-forge", "serve", "--help")
    assert result.returncode == 0, result.stderr
    assert "--colony" in result.stdout
    assert "preparation is complete" in result.stderr
    assert "-m pip install --quiet -e ../sdk/python -e ." in calls
    assert "npm --prefix web ci --silent" in calls
    assert "npm --prefix web run build --silent" in calls
    assert not any("uvicorn" in call or "meerkat_mobkit" in call for call in calls)


@pytest.mark.parametrize("defect", ["missing", "wrong_version", "wrong_project"])
def test_rejects_incomplete_or_mixed_checkout_before_creating_the_venv(checkout, defect):
    root, sdk, run = checkout
    project = sdk / "pyproject.toml"
    if defect == "missing":
        project.unlink()
    else:
        key = "version" if defect == "wrong_version" else "name"
        project.write_text(project.read_text().replace(f'{key} = "', f'{key} = "1', 1))
    result, calls = run("meta-forge", "--help")
    assert result.returncode != 0 and "meerkat-meta pin" in result.stderr
    assert not (root / ".venv").exists()
    assert not any("pip install" in call for call in calls)


def test_missing_meta_builder_api_stops_before_frontend_and_server(checkout):
    root, _, run = checkout
    (root / "meerkat_meta.py").write_text("class Meta:\n    builder = object\n")
    result, calls = run("start.sh", "--prepare-only")
    assert result.returncode != 0 and "gateway_init_timeout" in result.stderr
    assert not any("npm" in call or "uvicorn" in call for call in calls)


def test_plain_source_start_requires_a_guide_gateway_before_preparation(checkout):
    root, _, run = checkout
    result, calls = run("start.sh")
    assert result.returncode != 0
    assert "Guide gateway" in result.stderr and "./meta-forge serve --colony" in result.stderr
    assert not (root / ".venv").exists()
    assert not any("pip install" in call or "npm" in call or "uvicorn" in call for call in calls)


def test_custom_host_factory_still_launches_after_source_preparation(checkout):
    _, _, run = checkout
    result, calls = run("start.sh", META_FORGE_APPLICATION_HOST_FACTORY="operator:make_host")
    assert result.returncode == 0, result.stderr
    assert calls[-1].startswith("-m uvicorn launchkit.application_host_launch:create_app --factory ")


@pytest.mark.parametrize("failure", ["pip", "npm"])
def test_launcher_retries_partial_setup_then_reuses_prepared_checkout(checkout, tmp_path, failure):
    root, _, run = checkout
    launch = ("meta-forge", "serve", "--colony", "--help")
    result, calls = run(*launch, FAIL_STEP=failure)
    assert result.returncode == (1 if failure == "pip" else 17), result.stderr
    assert (root / ".venv/bin/python").is_file()
    assert not any("launchkit.cli" in call for call in calls)

    # The caller's Python search path must not affect preparation on retry.
    (tmp_path / "tomllib.py").write_text("raise SystemExit(89)\n")
    for _ in range(2):
        result, calls = run(*launch, PYTHONPATH=str(tmp_path))
        assert result.returncode == 0, result.stderr
        assert "--colony" in result.stdout
    assert calls.count("-m venv .venv") == 1
    assert calls.count("-m pip install --quiet -e ../sdk/python -e .") == 2
    assert calls.count("npm --prefix web run build --silent") == 1


def test_checkout_upgrade_and_failed_repreparation_invalidate_setup(checkout):
    root, sdk, run = checkout
    launch = ("meta-forge", "--help")
    result, _ = run(*launch)
    assert result.returncode == 0, result.stderr
    ready = root / ".venv/.forge-source-ready"
    newer = ready.stat().st_mtime + 5
    os.utime(sdk / "pyproject.toml", (newer, newer))
    result, calls = run(*launch)
    assert result.returncode == 0, result.stderr
    assert calls.count("npm --prefix web run build --silent") == 2
    result, _ = run("start.sh", "--prepare-only", FAIL_STEP="npm")
    assert result.returncode == 17
    assert not ready.exists()
    result, calls = run(*launch)
    assert result.returncode == 0, result.stderr
    assert calls.count("npm --prefix web run build --silent") == 3


def test_no_arguments_in_a_checkout_open_the_colony_browser(checkout):
    _, _, run = checkout
    result, calls = run("meta-forge", CAPTURE_CLI="yes")
    assert result.returncode == 0, result.stderr
    assert "-B -P -m launchkit.cli serve --colony" in calls
