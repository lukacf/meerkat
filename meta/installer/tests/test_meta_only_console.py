"""Boot the installed ordinary app with its real password-protected Console.

Set META_GATEWAY_BIN as in test_meta_only_turn and META_CONSOLE_WHEELS to a
directory containing only the offline dependency wheels for httpx, starlette,
uvicorn and PyJWT (including their transitive dependencies). The Build
acceptance, SDK packaging, catalog and loopback provider are test fixtures.

For an end-to-end ordinary bundle, also set META_BUNDLE_SDK_WHEEL to the
wheel installed in Forge and supply the complete offline host wheel set
(including MCP). Only this variant uses real SDK packaging.
"""
import asyncio
from dataclasses import replace
import hashlib
import json
import os
from pathlib import Path

import httpx
import pytest

from launchkit import deployment, deployment_application_bootstrap as bootstrap, deployment_worker
from launchkit.deployment_ports import require_available_console_port
from launchkit.templates_v2.console_presentation import URLS
from test_meta_only_turn import meta_installed, model, ordinary_build, real_meta_product
from test_meta_toolkit_runtime_selection import put


@pytest.fixture
def meta_product(real_meta_product):
    product = real_meta_product
    wheels = tuple(put(product.root / path.name, path.read_bytes())
        for path in sorted(Path(os.environ["META_CONSOLE_WHEELS"]).glob("*.whl")))
    assert wheels, "META_CONSOLE_WHEELS should contain the offline Console dependency wheels."
    lines = []
    for wheel in wheels:
        name, version, _ = wheel.path.name.split("-", 2)
        lines.append(f"{name}=={version} --hash=sha256:{wheel.sha256}\n")
    requirements = put(product.target.dependency_requirements.path, "".join(lines).encode())
    product.target = replace(product.target, dependency_requirements=requirements, dependency_wheels=wheels)
    if wheel_path := os.environ.get("META_BUNDLE_SDK_WHEEL"):
        _relocate_bundle(product, Path(wheel_path))
    return product


def _relocate_bundle(product, wheel_path):
    from launchkit import ordinary_bundle
    from launchkit.meta_host_startup import ExactFile

    target = product.target
    root = product.root
    wheel = put(root / wheel_path.name, wheel_path.read_bytes())

    def pin(item):
        return [item.path.relative_to(root).as_posix(), item.sha256]

    # This fixture generates its own pins. In production the host approves
    # the manifest and its source identity independently.
    lines = [f"artifact_root = {json.dumps(root.name)}", 'source_commit = "' + "a" * 40 + '"',
        "[application]", f"target = {json.dumps(target.target)}", f"version = {json.dumps(target.meta.version)}",
        f"meta_wheel = {json.dumps(pin(wheel))}",
        f"dependency_wheels = {json.dumps([pin(item) for item in target.dependency_wheels])}"]
    for field in ("gateway", "model_catalog", "dependency_requirements"):
        lines.append(f"{field} = {json.dumps(pin(getattr(target, field)))}")
    manifest = put(root.parent / "approved.toml", ("\n".join(lines) + "\n").encode())
    packed = root.parent / "packed"
    ordinary_bundle.pack(manifest.path, manifest.sha256, packed)
    moved = packed.rename(root.parent / "moved bundle")
    root.rename(root.parent / "original removed from service")
    product.target = ordinary_bundle.verify(moved / "approved.toml", manifest.sha256).target
    product.gateway = ExactFile(product.target.gateway.path, product.target.gateway.sha256)


@pytest.mark.skipif(not os.environ.get("META_CONSOLE_WHEELS"),
    reason="Set META_CONSOLE_WHEELS to the offline Console wheels for the installed Console test.")
async def test_ordinary_team_serves_console_without_connect(meta_installed, unused_tcp_port):
    installation = meta_installed
    root, directory = installation.destination, installation.directory
    settings = deployment_worker.read_settings(root)
    deployment.write_private_settings(root, {**settings, "MOBKIT_PORT": str(unused_tcp_port)})
    admission, _ = bootstrap.retain_bootstrap_admission(directory,
        deployment.read_receipt(directory), installation.original)
    await installation.service.shutdown()
    await installation.implementation.shutdown()

    supervisor = deployment_worker.Supervisor(directory)
    definition = json.loads((root / "deployment.json").read_bytes())
    ready = asyncio.Event()
    running = asyncio.create_task(supervisor.start(definition, bootstrap_selection=admission,
        on_ready=ready.set))
    started = asyncio.create_task(ready.wait())
    try:
        await asyncio.wait({running, started}, timeout=180, return_when=asyncio.FIRST_COMPLETED)
        assert ready.is_set(), "\n".join(row["text"] for row in supervisor.logs)
        child = supervisor.child
        receipt = deployment.read_receipt(directory)
        assert receipt["health"] == "ready" and receipt["startup_console_health"]["status"] == "pass"
        origin = f"http://127.0.0.1:{unused_tcp_port}"
        assert receipt["console_url"] == origin + "/console"
        async with httpx.AsyncClient(base_url=origin, trust_env=False) as client:
            assert (await client.get("/console")).headers["location"] == "/login"
            assert (await client.get("/login")).status_code == 200
            nonce, = (value for name, value in client.cookies.items() if name.endswith("_login"))
            login = await client.post("/login", headers={"Origin": origin},
                data={"nonce": nonce, "password": settings["CONSOLE_LOGIN_PASSWORD"]})
            assert login.status_code == 303
            roster = (await client.get("/console/identities")).raise_for_status().json()
            assert {row["identity"] for row in definition["agents"]} <= {
                row["identity"] for row in roster["identities"]}
            document = (await client.get("/console")).raise_for_status().text
            assert "data-forge-console-shell" in document
            for asset in (URLS["setup_js"], URLS["toolkit_ui_js"]):
                assert asset not in document
                assert (await client.get(asset)).status_code == 404
            for asset in (URLS["shell_js"], URLS["shell_css"]):
                assert asset in document
                content = (await client.get(asset)).raise_for_status().content
                assert content == (root / Path(asset).name).read_bytes()
            for asset in ("/console/assets/console-app.js", "/console/assets/console-app.css"):
                content = (await client.get(asset)).raise_for_status().content
                # The native page names each bundle by its SHA-256 prefix.
                assert f"{asset}?v={hashlib.sha256(content).hexdigest()[:12]}" in document
    finally:
        supervisor.stop.set()
        started.cancel()
        await asyncio.gather(started, return_exceptions=True)
        await running
    assert child.returncode == 0 and supervisor.child is None, supervisor.logs
    require_available_console_port(unused_tcp_port)
