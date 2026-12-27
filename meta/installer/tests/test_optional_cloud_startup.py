"""Local startup must not depend on having usable cloud deployment paths."""

import os
from pathlib import Path
import subprocess
import sys

import pytest


@pytest.mark.parametrize("location", ["home", "config", "cli", "forge", "valid"])
def test_local_startup_with_optional_cloud_paths(tmp_path, location):
    home = tmp_path / ("home 100%" if location == "home" else "ordinary home")
    config = home / ("~config" if location == "config" else "config")
    tools = tmp_path / ("tools 100%" if location == "cli" else "tools")
    for folder in (home, config, tools):
        folder.mkdir(mode=0o700)
    cli = tools / "gcloud"
    cli.write_text('#!/bin/sh\ntouch "$HOME/invoked"\nexit 1\n')
    cli.chmod(0o700)
    forge = home / ("forge 100%" if location == "forge" else "forge")
    env = {"HOME": str(home), "CLOUDSDK_CONFIG": str(config),
           "PATH": os.pathsep.join((str(tools), os.defpath)), "META_FORGE_HOME": str(forge)}
    subprocess.run([sys.executable, "-B", "-c", """
import asyncio
import sys
from launchkit import server
assert server.forge_release()
command = server.gcp_preflight.command
assert command.available == (sys.argv[1] == "valid")
if command.available:
    assert server.remote_deployment.cloud_transport is not None
    from unittest.mock import patch
    with patch.object(server.subprocess, "run") as run:
        run.return_value.returncode = 1
        assert server.cloud_capability()["available"]
        assert run.call_args.args[0][0] == command.executable
        assert run.call_args.kwargs["env"] == command.environment
else:
    assert server.remote_deployment.cloud_transport is None
    capability = server.cloud_capability()
    assert capability["available"] is False and "path" in capability["reason"]
    accounts, checks, usable = asyncio.run(server.gcp_preflight._accounts())
    assert not accounts and not usable and checks[0]["status"] == "blocked"
    assert "path" in checks[0]["detail"] and "restart" in checks[0]["action"]
""", location], env=env, cwd=Path(__file__).resolve().parents[1], check=True, timeout=45)
    assert not (home / "invoked").exists()
