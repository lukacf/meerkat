"""From meta/installer run python -m tests.docker_colony_smoke with a local Docker daemon.

Builds or reuses the Forge image. Only temporary test teams use this daemon.
Uses no provider account. Cleans up the test projects, keeping the shared image.
"""
from contextlib import ExitStack
import io
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import zipfile

import httpx

from launchkit.blueprint import starter_blueprint
from launchkit.docker_colony import build_archive


def ready_team(project, password):
    spec = json.loads((project / "team/deployment.json").read_text())
    origin = f"http://127.0.0.1:{spec['port']}"
    with httpx.Client(base_url=origin, trust_env=False, timeout=10) as client:
        assert client.get("/console/identities").status_code == 401
        assert client.get("/login").status_code == 200
        nonce, = (v for k, v in client.cookies.items() if k.endswith("_login"))
        response = client.post("/login", data={"nonce": nonce, "password": password},
                               headers={"Origin": origin})
        assert response.status_code == 303
        assert client.get("/console/").status_code == 200
        rows = client.get("/console/identities").raise_for_status().json()["identities"]
    actual = {i["identity"]: i["session_id"] for i in rows if i["health"] == "ready"}
    assert set(actual) == {i["identity"] for i in spec["agents"]} and all(actual.values())
    return actual


def run_smoke():
    images, rosters = [], []
    with tempfile.TemporaryDirectory() as directory, ExitStack() as cleanup:
        for index in range(2):
            slug = "smoke-" + secrets.token_hex(8)
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                port = sock.getsockname()[1]
            plan = starter_blueprint().model_dump(mode="json")
            plan["project"].update(name=f"Smoke test {index}", slug=slug)
            plan["target"] = "linux"
            plan["advanced"]["port"] = port
            plan["agent_classes"][0]["instructions"] = f"Report to the owner of team {index}."
            with zipfile.ZipFile(io.BytesIO(build_archive(plan))) as archive:
                archive.extractall(directory)

            project = Path(directory, slug + "-docker")
            if index == 0:
                # Linux bind mounts preserve owner-only ZIP extraction permissions.
                for entry in (project / "team").rglob("*"):
                    entry.chmod(0o700 if entry.is_dir() else 0o600)
            env = {k: v for k, v in os.environ.items() if not k.startswith("COMPOSE_")}
            env["COMPOSE_PROJECT_NAME"] = "forge-" + slug

            def run(*command, ok=True, data=None, cwd=project, environment=env):
                result = subprocess.run(command, cwd=cwd, env=environment, text=True, input=data,
                                        capture_output=True, timeout=900)
                if ok != (result.returncode == 0):
                    raise RuntimeError(f"{command[:3]} returned {result.returncode}. {result.stderr[-500:]}")
                return result.stdout.strip()

            cleanup.callback(run, "docker", "compose", "down", "--volumes", "--timeout", "90")
            run("sh", "deploy.sh", "--prepare")
            if index == 0:
                assert (project / "team/deployment.json").stat().st_mode & 0o777 == 0o600
            password = secrets.token_urlsafe(32)
            settings = json.dumps({"CONSOLE_LOGIN_PASSWORD": password,
                                   "OPENAI_API_KEY": "offline-smoke-placeholder"})
            run("sh", "deploy.sh", "--stdin", data=settings)
            container = run("docker", "compose", "ps", "-q", "colony")
            images.append(run("docker", "inspect", "--format", "{{.Image}}", container))
            rosters.append(ready_team(project, password))
            if index == 0:
                run("sh", "deploy.sh", "--stdin", data=settings, ok=False)
                run("docker", "compose", "down", "--timeout", "90")
                run("sh", "deploy.sh", "--stdin", data="{}", ok=False)
                run("sh", "deploy.sh", "--start")
                assert ready_team(project, password) == rosters[0]
        assert images[0] == images[1]
        assert not set(rosters[0].values()).intersection(rosters[1].values())
        print("Shared image, separate sessions, private Console and saved state verified.")


if __name__ == "__main__":
    run_smoke()
