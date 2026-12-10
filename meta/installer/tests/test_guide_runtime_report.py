"""What Forge reports of the runtime its trusted launcher selected for its own agents.

/api/capabilities carries this report as guide_runtime. It names the Meta and Core
versions of the selection and, for a selected gateway file, its digest; never the
gateway's path, a source revision or the model route. No server runs here.
"""
import hashlib
import json
from types import SimpleNamespace

import pytest

from launchkit import bootstrap, guide_sdk
from launchkit.connect_installer_caller import ExactFile


@pytest.fixture
def gateway(tmp_path):
    tmp_path.chmod(0o700)
    path = tmp_path / "inert-rpc-gateway"
    path.write_bytes(b"inert test fixture, never execute\n")
    path.chmod(0o700)
    return ExactFile(path, hashlib.sha256(path.read_bytes()).hexdigest())


def test_without_a_selection_the_report_is_none(monkeypatch):
    # The developer entry: no trusted launcher selected a runtime for the guide.
    monkeypatch.setattr(bootstrap, "_selected_guide_runtime", None)
    assert bootstrap.public_guide_runtime() is None


def test_a_selected_gateway_is_reported_by_version_and_digest_and_nothing_private(gateway, monkeypatch):
    route = {"provider": "openai", "model": "gpt-5.5"}
    selected = bootstrap.SelectedGuideRuntime(gateway, guide_sdk.SELECTED_VERSION, guide_sdk.declared_core_version(),
                                              "a" * 40, "b" * 40, route)
    monkeypatch.setattr(bootstrap, "_selected_guide_runtime", selected)
    value = bootstrap.public_guide_runtime()
    assert value == {"sdk": "meerkat-meta", "version": guide_sdk.SELECTED_VERSION,
                     "core_version": guide_sdk.declared_core_version(), "gateway_sha256": gateway.sha256}
    text = json.dumps(value)
    for private in (str(gateway.path), str(gateway.path.parent), "a" * 40, "b" * 40, "gpt-5.5", "openai"):
        assert private not in text, private


def test_a_selection_that_is_no_gateway_file_names_no_digest(monkeypatch):
    # A process-local transport or a protected runtime: selected, with versions, and no gateway file of its own.
    selected = SimpleNamespace(version=guide_sdk.SELECTED_VERSION, core_version=guide_sdk.declared_core_version(),
                               recheck=lambda: None)
    monkeypatch.setattr(bootstrap, "_selected_guide_runtime", selected)
    assert bootstrap.public_guide_runtime() == {"sdk": "meerkat-meta", "version": guide_sdk.SELECTED_VERSION,
                                                "core_version": guide_sdk.declared_core_version(),
                                                "gateway_sha256": None}
