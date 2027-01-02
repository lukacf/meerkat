"""Run the ordinary Forge team in a container. Only the login front is published."""
from __future__ import annotations

import getpass
import http.client
from importlib.metadata import version
import json
import os
from pathlib import Path
import sys
import tomllib

from application_configuration import RESERVED, application_fields, validate_configuration_values
from console_configuration import (console_authentication_choice, console_operator,
    validate_console_configuration_values)
from setup import private_values, save_values
from storage_setup import project_lock
from recovery import check_marker, upgrade

ROOT = Path(__file__).resolve().parent
SETTINGS = ROOT / ".mobkit/docker.env"


def settings_fields(spec):
    fields = list(spec["environment"])
    reserved = RESERVED - {"OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GEMINI_API_KEY", "FILES_ROOT"}
    for field in fields:
        if field["key"] in reserved or field["key"].startswith((
                "CONSOLE_", "MOBKIT_", "PYTHON", "LD_", "DYLD_", "XDG_", "DOCKER_", "COMPOSE_")):
            raise ValueError("A setup input uses a reserved host setting.")
    fields.extend(application_fields(ROOT, {field["key"] for field in fields}))
    if console_authentication_choice(ROOT, fields) != "local-password":
        raise ValueError("This container requires the Forge Console login.")
    return fields


def validate(fields, values, operator):
    allowed = {field["key"] for field in fields} - {"FILES_ROOT"}
    if (set(values) - allowed or values.get("CONSOLE_USER_ID") != operator
            or not all(isinstance(v, str) for v in values.values())):
        raise ValueError("Use the fields in settings.example.json and keep the generated Console user.")
    validate_configuration_values(fields, values)
    validate_console_configuration_values(fields, values, "local-password")


def read_input(stream):
    def unique(pairs):
        result = dict(pairs)
        if len(result) != len(pairs):
            raise ValueError
        return result

    raw = stream.read(256 * 1024 + 1)
    try:
        if len(raw) > 256 * 1024:
            raise ValueError
        values = json.loads(raw, object_pairs_hook=unique)
    except (ValueError, RecursionError):
        raise ValueError("Supply one JSON settings object of at most 256 KiB on standard input.") from None
    if not isinstance(values, dict) or "CONSOLE_USER_ID" in values:
        raise ValueError("Supply just the keys in settings.example.json.")
    return values


def configure(spec, fields, operator, *, from_stdin):
    with project_lock(ROOT):
        check_marker(ROOT, spec)
        saved, original = private_values(SETTINGS)
        if from_stdin:
            values = read_input(sys.stdin.buffer)
        else:
            if not sys.stdin.isatty():
                raise ValueError("Use an interactive terminal or supply settings with setup --stdin.")
            values = {}
            print(f"Console user is {operator}. Enter keeps an existing value.")
            for field in fields:
                key = field["key"]
                if key in {"CONSOLE_USER_ID", "FILES_ROOT"}:
                    continue
                read = getpass.getpass if field["secret"] else input
                suffix = " (saved)" if saved.get(key) else "" if field["required"] else " (optional)"
                value = read(field["label"] + suffix + ": ") or saved.get(key) or field.get("default")
                if value:
                    values[key] = value
        values["CONSOLE_USER_ID"] = operator
        validate(fields, values, operator)
        save_values(SETTINGS, values, original)
        print("Private settings saved in the colony volume.")


def healthy(spec):
    # This is the same signed, read-only probe used for native installations.
    # A login page alone is not evidence of a working gateway or a ready team.
    from console_auth import health_headers
    conn = http.client.HTTPConnection("127.0.0.1", spec["port"], timeout=5)
    try:
        conn.request("GET", "/console/identities", headers=health_headers(ROOT, settings_path=SETTINGS))
        response = conn.getresponse()
        if response.status != 200:
            return False
        rows = json.load(response)["identities"]
        expected = {agent["identity"] for agent in spec["agents"]}
        ready = {row["identity"] for row in rows if row["health"] == "ready"}
        return bool(expected) and expected <= ready
    except (OSError, ValueError, KeyError, http.client.HTTPException):
        return False
    finally:
        conn.close()


def main():
    import app
    from console_auth import ConsoleFront

    os.umask(0o077)
    spec = app.load_spec()
    if not app.public_meta_package(spec) or spec["mobkitVersion"] != version("meerkat-meta"):
        raise ValueError("This team requires its matching Forge runtime image.")
    fields = settings_fields(spec)
    operator = console_operator(tomllib.loads((ROOT / "config/access.toml").read_text()))
    args = sys.argv[1:]
    if args in (["setup"], ["setup", "--stdin"]):
        return configure(spec, fields, operator, from_stdin=len(args) == 2)
    if args == ["health"]:
        return 0 if healthy(spec) else 1
    if args not in (["serve"], ["--doctor"], ["upgrade"]):
        raise ValueError("Expected setup, --doctor, serve, upgrade or health.")

    values, saved = private_values(SETTINGS)
    if saved is None:
        raise ValueError("Run docker compose run --rm colony setup before starting the colony.")
    validate(fields, values, operator)
    if args == ["upgrade"]:
        return upgrade(ROOT, spec)
    if args == ["--doctor"]:
        with project_lock(ROOT):
            check_marker(ROOT, spec)
    os.environ.update(values)
    Path.home().mkdir(mode=0o700, exist_ok=True)
    # The gateway remains private even on the Compose network. Only the
    # authenticated front accepts the host's loopback port mapping.
    ConsoleFront.listen_host = "0.0.0.0"
    if args == ["serve"]:
        sys.argv = sys.argv[:1]
    app.main()


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, RuntimeError, EOFError, KeyboardInterrupt) as error:
        sys.exit(str(error) or "Setup interrupted.")
