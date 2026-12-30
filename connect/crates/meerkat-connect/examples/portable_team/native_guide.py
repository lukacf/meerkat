"""Run the browser interview through a real Guide using two local model fixtures.

Loaded by local_acceptance.py in its private child. Only the model replies
are scripted. The SDK, gateway, tools, compiler, and operator are real.
"""
import asyncio
import hashlib
import http.server
import json
import os
from pathlib import Path
import sys
import threading

from acceptance import CONFIG, Provider
from guided_download import exercise, FORGE


def setup_model(model, turns):
    model.calls, model.paths, model.replies = [], [], {}
    model.reads, model.arguments = {}, {}

    def reference(request):
        # Read the same inspection a model would use. Evidence IDs must
        # come from the current interview, including after the first turn.
        row = next(item for item in reversed(request["input"]) if item.get("type") == "function_call_output")
        result = json.loads(row["output"])
        context = result["guided_setup"]
        current = context["current_user_message"]
        for choice in context.get("answered_choices", []):
            if choice["message_id"] == current["id"]:
                current["selected"] = [option["id"] for option in choice["selected_options"]]
        texts = []
        for item in request["input"]:
            content = item.get("content", [])
            if isinstance(content, str):
                texts.append(content)
            else:
                texts.extend(part["text"] for part in content or [] if part.get("type") == "input_text")
        prompt = next(text for text in reversed(texts) if "This Forge has a local colony terminal" in text)
        model.response = asyncio.run(model.respond(prompt, result["blueprint"], guide_context=context))
        return {"topic": "all"}

    for offset in range(0, turns * 5, 5):
        model.reads.update({offset: "inspect_blueprint", offset + 1: "read_design_reference",
                            offset + 2: "propose_blueprint", offset + 3: "publish_guide_step"})
        model.arguments[offset] = {"include_schema": False}

        model.arguments[offset + 1] = reference
        model.arguments[offset + 2] = lambda _: {"blueprint": model.response["proposal"], "summary": "Local team"}
        model.arguments[offset + 3] = lambda _: model.response["guide"]
        model.replies[offset + 4] = "Review the design in Forge."


def interview(root, node, operator):
    if sys.platform != "linux":
        raise SystemExit("The native Guide exercise needs Linux model configuration custody.")
    sys.path[:0] = [str(FORGE), str(FORGE.parent / "sdk/python")]
    gateway = Path(os.environ["CONNECT_GUIDE_GATEWAY"])
    revision = os.environ["CONNECT_GUIDE_REVISION"]
    assert Path.home() == root and os.environ["META_FORGE_HOME"] == str(root / "forge")
    os.umask(0o077)
    credentials = Path(os.environ["XDG_CONFIG_HOME"])
    credentials.mkdir(exist_ok=True, mode=0o700)
    os.environ.update(GUIDE_FIXTURE="fixture-only", HTTPS_PROXY="http://127.0.0.1:1",
                      HTTP_PROXY="http://127.0.0.1:1", NO_PROXY="127.0.0.1,localhost,::1")
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as model:
        select_gateway(gateway, revision, root, model, credentials)
        studio = os.getenv("CONNECT_LOCAL_STUDIO") == "1"
        turns = 7 if studio else 2
        setup_model(model, turns)
        worker = threading.Thread(target=model.serve_forever)
        worker.start()
        try:
            asyncio.run(exercise(root, node, studio, operator, daily_start=os.getenv("CONNECT_DAILY_START", ""),
                                 native_model=model))
            assert len(model.calls) == turns * 5
            assert "This Forge has a local colony terminal" in json.dumps(model.calls[0]["input"])
            print(f"Native Guide completed {turns} turns.")
        finally:
            model.shutdown()
            worker.join()


def select_gateway(gateway, revision, root, model, credentials):
    from launchkit import bootstrap, guide_sdk
    from launchkit.meta_host_startup import ExactFile, _ModelConfiguration
    config = root / "guide.toml"
    config.write_text(CONFIG.format(port=model.server_port).replace("OPENAI_API_KEY", "GUIDE_FIXTURE"))
    pin = ExactFile(config, hashlib.sha256(config.read_bytes()).hexdigest())
    custody = _ModelConfiguration.observe({"host_config": pin.pin(), "credential_config_root": str(credentials)})
    selected = bootstrap.SelectedGuideRuntime(
        gateway=ExactFile(gateway, gateway.name.removeprefix("rpc_gateway-")),
        version=guide_sdk.SELECTED_VERSION, core_version=guide_sdk.declared_core_version(),
        meta_source=revision, core_source=revision,
        _model_route={"provider": "openai", "model": "gpt-5.4", "meerkat_config_path": str(config),
                      "auth_binding": {"realm": "global", "binding": "loopback"}},
        _model_custody=custody)
    bootstrap.configure_selected_guide_runtime(selected)
