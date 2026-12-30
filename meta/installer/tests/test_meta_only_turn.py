"""Exercise a deployed ordinary team against a real local Meta RPC gateway.

Run on Linux x86-64 with META_GATEWAY_BIN pointing at this checkout's rpc_gateway.
Only the Build acceptance, wheel metadata, catalog and model provider are fixtures.
The installed SDK sources, application, ordinary startup and durable state are real.
"""
import asyncio
from dataclasses import replace
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import subprocess
import threading

import pytest

from launchkit import deployment, deployment_application_bootstrap as bootstrap
from launchkit.meta_host_startup import ExactFile
from launchkit.runtime_candidates import ArtifactFile, PRODUCT_TARGETS
from launchkit.runtime_dependencies import platform_target
from test_meta_only_install import meta_installed, ordinary_build
from test_meta_runtime_selection import make_meta_product
from test_meta_toolkit_runtime_selection import put


# A complete, finite application. The real installed child enters app.main,
# starts the durable members, waits for its own turn, and settles its gateway.
_APPLICATION_SOURCE = """
def build(context):
    from importlib.util import find_spec
    import meerkat_meta
    from pathlib import Path
    import sys

    assert find_spec("meerkat_toolkit") is None
    assert find_spec("meerkat_connect") is None
    assert Path(meerkat_meta.__file__).is_relative_to(sys.prefix)

    class DailyReview:
        async def start(self):
            lead = context.runtime.agent(context.deployment["entrypoint"])
            reply = await lead.send_and_wait("Review today's open items.", require_attribution=True)
            print(f"Daily review: {reply}", flush=True)
            context.stop_event.set()

    return DailyReview()
"""


@pytest.fixture
def real_meta_product(tmp_path, model, monkeypatch):
    binary = os.environ["META_GATEWAY_BIN"]
    product = make_meta_product(tmp_path)
    sdk = Path(__file__).resolve().parents[2] / "sdk/python"
    product.wheel.payload = {path.relative_to(sdk).as_posix(): path.read_bytes()
        for path in sorted((sdk / "meerkat_meta").rglob("*"))
        if path.suffix == ".py" or path.name == "py.typed"}
    content, meta = product.wheel.selected()
    wheel = put(product.target.meta_wheel.path, content)
    path = product.gateway.path
    shutil.copyfile(binary, path)
    with path.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    product.gateway = ExactFile(path, digest)
    product.model_configuration, _ = model
    monkeypatch.setenv("XDG_CONFIG_HOME", product.model_configuration["credential_config_root"])
    product.target = replace(product.target, meta=meta, meta_wheel=wheel,
        gateway=ArtifactFile(path, path.stat().st_size, digest))
    return product


@pytest.fixture
def meta_product(real_meta_product):
    real_meta_product.application_source = _APPLICATION_SOURCE
    return real_meta_product


@pytest.fixture
def model(tmp_path):
    if not os.environ.get("META_GATEWAY_BIN"):
        pytest.skip("Set META_GATEWAY_BIN to the local Meta rpc_gateway for the installed turn test.")
    if platform_target() != PRODUCT_TARGETS["linux-x86_64"]:
        pytest.skip("This test selects a Linux x86-64 gateway and host model configuration.")
    requests = []

    class Provider(BaseHTTPRequestHandler):
        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            requests.append(body)
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            reply = f"meerkat-ordinary-reply-{len(requests)}"
            for event in [
                {"type": "response.output_text.delta", "delta": reply},
                {"type": "response.completed", "response": {"status": "completed",
                    "usage": {"input_tokens": 5, "output_tokens": 1}}},
            ]:
                self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())

    with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        config = put(tmp_path / "config.toml", f"""
[realm.global]
default_binding = "loopback"

[realm.global.backend.fixture]
provider = "openai"
backend_kind = "openai_api"
base_url = "http://127.0.0.1:{server.server_port}/v1"

[realm.global.auth.fixture]
provider = "openai"
auth_method = "api_key"
source = {{ kind = "env", env = "OPENAI_API_KEY" }}

[realm.global.binding.loopback]
backend_profile = "fixture"
auth_profile = "fixture"
""".encode())
        root = tmp_path / "xdg"
        root.mkdir(mode=0o700)
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            yield {"host_config": ExactFile(config.path, config.sha256).pin(),
                "credential_config_root": str(root)}, requests
        finally:
            server.shutdown()
            worker.join()


async def test_exported_team_restores_ordinary_turn_without_connect(meta_installed, model, tmp_path):
    installation = meta_installed
    configuration, requests = model
    inputs = installation.original
    assert inputs["kind"] == "ordinary" and inputs["model_configuration"] == configuration
    directory = installation.directory
    admission, _ = bootstrap.retain_bootstrap_admission(directory,
        deployment.read_receipt(directory), inputs)
    await installation.service.shutdown()
    await installation.implementation.shutdown()

    root = installation.destination
    arguments = bootstrap.bootstrap_child_arguments(directory, admission)
    for turn in (1, 2):
        child = await asyncio.to_thread(subprocess.run, [root / ".venv/bin/python", *arguments],
            env={"HOME": str(tmp_path), "PATH": os.defpath},
            cwd=root, timeout=180, capture_output=True, text=True)
        assert child.returncode == 0, child.stdout + child.stderr
        assert len(requests) == turn, child.stdout + child.stderr
        assert f"Daily review: meerkat-ordinary-reply-{turn}" in child.stdout
        history = requests[-1]["input"]
        assert json.dumps(history).count("Review today's open items.") == turn
    assert any(item.get("role") == "assistant" and "meerkat-ordinary-reply-1" in json.dumps(item)
        for item in history)
