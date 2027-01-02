"""Package a compiled agent team for a Docker host. Export never needs a daemon."""
from __future__ import annotations

import hashlib
import json
from pathlib import Path

from . import compiler, public_meta_runtime
from .generator import PackageFile, TEMPLATES


DOCKER = TEMPLATES / "docker"


def _runtime(files):
    # Only compiler-owned code enters the image. No plan, workspace, .env,
    # custom application, deployment target or connection data is a build input.
    static = {"app.py", "application_configuration.py", "connectors.py", "console_auth.py",
        "console_configuration.py", "console_presentation.py", "console_shell.py",
        "console_shell.mjs", "console_shell.css", "mcp_connections.py",
        "native_definition_continuity.py", "setup.py", "storage_setup.py",
        "native_console_login.py", "native_controller_review.py", "console_connect.py", "console_binding.py",
        "launchkit/__init__.py", "launchkit/connect_policy_input.py"}
    image = {"host/" + name: files[name] for name in sorted(static)}
    image.update({name: files[name] for name in ("requirements.sdk.txt", "requirements.txt", "install_gateway.py")})
    image["deployment.json"] = json.dumps({"mobkitVersion": public_meta_runtime.VERSION}) + "\n"
    for name in ("colony.py", "recovery.py"):
        image["host/" + name] = (DOCKER / name).read_text()
    image["Dockerfile"] = (DOCKER / "Dockerfile").read_text()
    return image


def _image_name(runtime):
    contents = json.dumps(runtime, sort_keys=True, separators=(",", ":")).encode()
    revision = hashlib.sha256(contents).hexdigest()[:20]
    return f"meerkat-forge-local/colony:{public_meta_runtime.VERSION}-{revision}"


def docker_package(value):
    from .ordinary_application_source import _console_source

    spec = compiler._spec(value)
    if reason := compiler.docker_unavailable_reason(spec):
        raise ValueError(reason)
    files = {f.path: f.content for f in compiler.generate_package(spec, public_runtime=True)}
    runtime = _runtime(files)
    team = {name: files[name] for name in ("blueprint.json", "deployment.json",
        "config/mob.toml", "config/console.toml", "config/connections.json")}
    for path, data in _console_source("operator").items():
        if path.startswith("application/"):
            runtime["host/" + path] = data.decode()
        else:
            team[path] = data.decode()
    runtime["host/application/__init__.py"] = "def build(context):\n    return object()\n"
    runtime[".dockerignore"] = "**\n" + "".join("!" + path + "\n" for path in sorted(runtime))
    name = _image_name(runtime)
    deployment = json.loads(team["deployment.json"])
    fields = deployment["environment"]
    settings = {field["key"]: field.get("default", "") for field in fields if field["key"] != "FILES_ROOT"}
    settings["CONSOLE_LOGIN_PASSWORD"] = ""

    def render(path):
        return ((DOCKER / path).read_text().replace("__IMAGE__", name)
            .replace("__SLUG__", spec.project.slug).replace("__PORT__", str(spec.advanced.port)))

    result = [PackageFile("compose.yaml", render("compose.yaml")),
        PackageFile("deploy.sh", render("deploy.sh"), 0o755),
        PackageFile("README.md", render("README.md")),
        PackageFile("settings.example.json", json.dumps(settings, indent=2) + "\n")]
    for prefix, entries in (("team", team), ("runtime", runtime)):
        result += [PackageFile(prefix + "/" + key, value) for key, value in sorted(entries.items())]
    hashes = "".join(f"{hashlib.sha256(item.as_bytes()).hexdigest()}  {item.path}\n" for item in result)
    return [*result, PackageFile("SHA256SUMS", hashes)]


def build_archive(value):
    spec = compiler._spec(value)
    return compiler.package_archive(spec.project.slug + "-docker", docker_package(spec))
