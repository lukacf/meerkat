"""Forge Docker exports are inert until the owner runs Compose on the destination."""
import hashlib
import io
import json
import os
import re
import subprocess
import sys
import zipfile

from fastapi.testclient import TestClient
import pytest

from launchkit import compiler, docker_colony, public_meta_runtime
from launchkit.blueprint import starter_blueprint
from launchkit.guide import guide_package_availability
from launchkit.server import app


def plan():
    value = starter_blueprint().model_dump(mode="json")
    value["target"] = "linux"
    return value


def export(value):
    response = TestClient(app).post("/api/blueprint/docker", json=value)
    assert response.status_code == 200, response.text[:400] if not response.is_success else ""
    folder = value["project"]["slug"] + "-docker"
    assert response.headers["content-disposition"] == f'attachment; filename="{folder}.zip"'
    with zipfile.ZipFile(io.BytesIO(response.content)) as archive:
        files = {p.removeprefix(folder + "/"): archive.read(p) for p in archive.namelist()}
        assert len(files) == len(archive.namelist())
        assert archive.getinfo(folder + "/deploy.sh").external_attr >> 16 == 0o100755
    checks = {path: digest for digest, path in (line.split("  ") for line in files["SHA256SUMS"].decode().splitlines())}
    assert checks == {path: hashlib.sha256(data).hexdigest() for path, data in files.items() if path != "SHA256SUMS"}
    return files


def test_exports_custom_teams_around_one_public_runtime():
    first, second = plan(), plan()
    second["project"].update(name="Incident Watch", slug="incident-watch")
    second["agent_classes"][0]["instructions"] = "Follow the incident to recovery."
    second["advanced"]["port"] = 4646
    a, b = export(first), export(second)
    runtime = {path: data for path, data in a.items() if path.startswith("runtime/")}
    assert runtime == {path: data for path, data in b.items() if path.startswith("runtime/")}
    assert b"Incident Watch" not in b"".join(runtime.values())
    assert json.loads(runtime["runtime/deployment.json"]) == {"mobkitVersion": public_meta_runtime.VERSION}
    assert runtime["runtime/requirements.sdk.txt"].decode() == public_meta_runtime.sdk_requirements()
    assert runtime["runtime/requirements.txt"].decode() == compiler.HOST_REQUIREMENTS
    assert b"--require-hashes" in runtime["runtime/Dockerfile"]
    assert b"python install_gateway.py" in runtime["runtime/Dockerfile"]
    assert b"USER 10001:10001" in runtime["runtime/Dockerfile"]
    assert b"Follow the incident to recovery." in b["team/deployment.json"]
    expected = {p.path: p.as_bytes() for p in compiler.generate_package(second, public_runtime=True)}
    for path in ("config/mob.toml", "config/connections.json", "config/console.toml", "deployment.json", "blueprint.json"):
        assert b["team/" + path] == expected[path]
    assert "compose.yaml" not in expected
    assert b'admins = ["forge-operator"]' in b["team/config/access.toml"]
    assert b"local-password" in runtime["runtime/host/application/console.json"]
    assert json.loads(b["settings.example.json"]) == {"CONSOLE_LOGIN_PASSWORD": "", "OPENAI_API_KEY": ""}
    assert a["team/config/mob.toml"] != b["team/config/mob.toml"]
    compose = b["compose.yaml"]
    assert b"127.0.0.1:4646:4646" in compose and b"context: ./runtime" in compose
    assert b"docker.sock" not in compose and b"privileged:" not in compose and b"OPENAI_API_KEY" not in compose
    assert b"state:/srv/colony/.mobkit" in compose and b"init: true" in compose
    tag = re.search(rb"image: (.+)", compose)[1]
    assert tag in a["compose.yaml"] and tag in b["deploy.sh"]
    assert b":" + public_meta_runtime.VERSION.encode() + b"-" in tag
    assert not any(p.endswith("/.env") for p in b)


def test_reuse_is_bound_to_image_inputs():
    original = docker_colony._image_name({"a": "first", "b": "second"})
    assert original == docker_colony._image_name({"b": "second", "a": "first"})
    assert original != docker_colony._image_name({"a": "first", "b": "changed"})


@pytest.mark.skipif(os.name != "posix", reason="The Docker host script uses POSIX permissions")
def test_prepare_from_owner_only_export(tmp_path):
    files = export(plan())
    for name, data in files.items():
        path = tmp_path / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        path.chmod(0o600)
    team = tmp_path / "team"
    (team / "config").chmod(0o700)
    (team / "config/unrelated").write_text("not a deployment input")
    # Exercise the exported host script without requiring a daemon in unit CI.
    stub = tmp_path / "docker"
    stub.write_text("#!/bin/sh\nexit 0\n")
    stub.chmod(0o700)

    def prepare():
        return subprocess.run(["sh", "deploy.sh", "--prepare"], cwd=tmp_path, umask=0o077,
                              env={**os.environ, "PATH": f"{tmp_path}:{os.environ['PATH']}"},
                              capture_output=True, text=True)

    stage = tmp_path / ".forge-inputs"
    stage.symlink_to(team, target_is_directory=True)
    assert prepare().returncode != 0
    stage.unlink()
    for _ in range(2):
        assert prepare().returncode == 0
        assert stage.stat().st_mode & 0o777 == 0o700
        assert (stage / "config").stat().st_mode & 0o777 == 0o755
        expected = {name[5:] for name in files if name.startswith("team/") and name != "team/blueprint.json"}
        assert {str(p.relative_to(stage)) for p in stage.rglob("*") if p.is_file()} == expected
        for name in expected:
            assert (stage / name).read_bytes() == files["team/" + name]
            assert (stage / name).stat().st_mode & 0o777 == 0o444
            assert (team / name).stat().st_mode & 0o777 == 0o600
    (team / "deployment.json").write_text("changed")
    assert prepare().returncode != 0
    assert (stage / "deployment.json").read_bytes() == files["team/deployment.json"]


@pytest.mark.parametrize("feature, reason", [
    ("knowledge", "Local knowledge"), ("credentials", "managed host"), ("stdio", "local MCP"),
])
def test_no_silent_substitution_for_native_dependencies(feature, reason):
    value = plan()
    if feature == "knowledge":
        value["knowledge"]["mode"] = "local"
    if feature == "credentials":
        value["agent_classes"][0]["model_auth"] = "managed_host"
    if feature == "stdio":
        value["connections"] = [{"id": "local", "name": "Local", "transport": "stdio", "command": "host-helper"}]
    response = TestClient(app).post("/api/blueprint/docker", json=value)
    assert response.status_code == 422 and reason in response.json()["detail"]
    assert compiler.package_preview(value)["package_availability"]["docker_unavailable"] == response.json()["detail"]
    assert "content-disposition" not in response.headers


def test_ordinary_export_admission_still_applies(monkeypatch):
    from launchkit import server
    monkeypatch.setattr(server.deployment, "agent_team_availability", lambda: {"available": False, "reason": "Unavailable"})
    client = TestClient(app)
    assert client.post("/api/blueprint/docker", json=plan()).status_code == 409


@pytest.mark.parametrize("key", ["CONSOLE_USER_ID", "HOME", "MOBKIT_PORT", "PYTHONPATH"])
def test_tool_inputs_cannot_reconfigure_host(key):
    value = plan()
    value["connections"] = [{"id": "remote", "name": "Remote", "transport": "http",
                             "url": "https://example.com/mcp", "required_environment": [key]}]
    response = TestClient(app).post("/api/blueprint/docker", json=value)
    assert response.status_code == 422
    assert key in response.json()["detail"] and "connection input" in response.json()["detail"]


@pytest.mark.parametrize("source", ["connection", "space_env", "token_env"])
def test_docker_preview_matches_export_and_keeps_native_available(source):
    value = plan()
    key = "CONSOLE_SPACE"
    if source == "connection":
        value["connections"] = [{"id": "remote", "name": "Remote", "transport": "http",
            "url": "https://example.com/mcp", "headers": {"X-Space": "${CONSOLE_SPACE}"},
            "setup_inputs": [{"name": key, "secret": False, "description": "fixture-label", "default": "fixture-value"}]}]
    else:
        value["knowledge"].update(mode="remote", url="https://example.com/mcp/agent")
        value["knowledge"][source] = key
        value["agent_classes"][0]["tools"]["knowledge"] = True
    client = TestClient(app)
    preview = client.post("/api/blueprint/validate", json=value).json()["package_availability"]
    assert preview["available"] and not preview["reason"]
    reason = preview["docker_unavailable"]
    assert key in reason and ("connection input" if source == "connection" else "knowledge") in reason
    assert "fixture-label" not in reason and "fixture-value" not in reason
    for selected in ("proposal", "blueprint"):
        guide = guide_package_availability({"id": "team", "version": 3, selected: value})
        assert guide["available"] and "docker_unavailable" not in guide
        assert guide["agent_team"] == preview
    refused = client.post("/api/blueprint/docker", json=value)
    assert refused.status_code == 422 and refused.json()["detail"] == reason
    assert client.post("/api/blueprint/package", json=value).status_code == 200


@pytest.mark.parametrize("source", ["required_environment", "header", "token_env", "space_env"])
def test_docker_workspace_name_is_not_a_service_input(source):
    value = plan()
    if source in ("token_env", "space_env"):
        value["knowledge"].update(mode="remote", url="https://example.com/mcp/agent")
        value["knowledge"][source] = "FILES_ROOT"
        value["agent_classes"][0]["tools"]["knowledge"] = True
    else:
        connection = {"id": "remote", "name": "Remote", "transport": "http", "url": "https://example.com/mcp"}
        if source == "header":
            connection["headers"] = {"X-Space": "${FILES_ROOT}"}
        else:
            connection["required_environment"] = ["FILES_ROOT"]
        value["connections"] = [connection]
        value["agent_classes"][0]["tools"]["mcp"] = [{"connection_id": "remote"}]
    response = TestClient(app).post("/api/blueprint/docker", json=value)
    assert response.status_code == 422
    assert "FILES_ROOT" in response.json()["detail"]
    assert compiler.package_preview(value)["package_availability"]["docker_unavailable"] == response.json()["detail"]


def test_docker_workspace_keeps_its_default_with_a_distinct_service_input():
    value = plan()
    value["agent_classes"][0]["tools"]["workspace"] = True
    value["agent_classes"][0]["tools"]["knowledge"] = True
    value["knowledge"].update(mode="remote", url="https://example.com/mcp/agent", space_env="SERVICE_SPACE")
    assert not compiler.package_preview(value)["package_availability"].get("docker_unavailable")
    files = export(value)
    settings = json.loads(files["settings.example.json"])
    assert "FILES_ROOT" not in settings and "SERVICE_SPACE" in settings
    fields = {f["key"]: f for f in json.loads(files["team/deployment.json"])["environment"]}
    assert not fields["FILES_ROOT"]["required"] and fields["SERVICE_SPACE"]["required"]


def test_exported_setup_and_stopped_upgrade_guards(tmp_path):
    # Import the exported files in isolation, without a service or Docker daemon.
    files = export(plan())
    for name, data in files.items():
        if name.startswith("runtime/host/"):
            path = tmp_path / name.removeprefix("runtime/host/")
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    subprocess.run([sys.executable, "-B", "-c", r"""
import io, json, os
from pathlib import Path
from colony import read_input
from recovery import check_marker, require_current

def refused(fn, *args, **kwargs):
    try:
        fn(*args, **kwargs)
    except ValueError as exc:
        assert "sentinel" not in str(exc)
    else:
        raise AssertionError(fn)

for invalid in (b'{"a": "sentinel", "a": "b"}', b'["sentinel"]',
                b'{"CONSOLE_USER_ID": "sentinel"}', b'{}' + b' ' * 262144):
    refused(read_input, io.BytesIO(invalid))
assert read_input(io.BytesIO(b'{"a":"b"}')) == {"a":"b"}
root = Path.cwd()
state = root / ".mobkit/state"
state.mkdir(parents=True)
marker = root / ".mobkit/launch-storage.json"
old = {"format": 1, "project": "alpha", "version": "0.9.42", "phase": "ready"}
spec = {"slug": "alpha", "mobkitVersion": "0.9.43"}
refused(check_marker, root, spec, upgrade=True)
marker.write_text(json.dumps(old))
os.chmod(marker, 0o600)
refused(check_marker, root, spec)
refused(check_marker, root, {**spec, "slug": "bravo"}, upgrade=True)
refused(check_marker, root, {**spec, "mobkitVersion": "0.9.41"}, upgrade=True)
assert check_marker(root, spec, upgrade=True) == old
report = {"mode":"dry_run", "state_dir":str(state), "errors":[], "renames":[], "twins":[],
          "ledger":[{"action":"recorded","domain":"meta-continuity","before":2}],
          "head_canonical_backfill":{"applied":False, "converted":[], "reconverted":[], "vanished":[],
                                     "skipped_unparseable":[], "failures":[]}, "findings":[]}
require_current(report, state)
for changes in ({"errors":["sentinel"]}, {"renames":[1]}, {"mode":"apply"}, {"ledger":[]},
                {"ledger":[{**report["ledger"][0],"action":"would-stamp"}]},
                {"head_canonical_backfill":{}}, {"findings":[{"severity":"warn"}]}):
    refused(require_current, {**report, **changes}, state)
assert json.loads(marker.read_text()) == old
"""], cwd=tmp_path, check=True)
