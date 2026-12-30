"""The Console's MCP door as the SDK names it: the launch option, the feature
capability of a gateway that serves the door, and the address the runtime
gives for it.

``test_console_mcp_real_gateway.py`` runs the same names against a built
gateway.
"""
from __future__ import annotations

import dataclasses

import meerkat_meta
from meerkat_meta import types as types_module
from meerkat_meta.builder import Meta, MetaBuilderConfig
from meerkat_meta.runtime import MetaRuntime


def _options(builder) -> dict:
    """The runtime options a launch from ``builder`` sends."""
    return MetaRuntime(builder._config)._build_init_params()["runtime_options"]


def _capabilities(features: list[str]):
    return types_module.CapabilitiesResult.from_dict(
        {
            "contract_version": "0.9.22",
            "methods": [],
            "loaded_modules": [],
            "feature_capabilities": features,
        }
    )


def test_the_builder_asks_for_the_door():
    assert _options(Meta.builder().console_mcp())["console_mcp"] is True
    assert _options(Meta.builder().console_mcp(True))["console_mcp"] is True


def test_the_builder_can_say_that_there_is_no_door():
    assert _options(Meta.builder().console_mcp(False))["console_mcp"] is False


def test_a_launch_that_does_not_name_the_door_sends_nothing_about_it():
    assert "console_mcp" not in _options(Meta.builder())


def test_the_option_moves_no_earlier_field_of_the_builders_config():
    # The config is a plain dataclass: a field put between two others shifts
    # every later one for a caller that constructs the config by position.
    # The Console's allowed origins were the last field before the door's
    # option was added.
    names = [field.name for field in dataclasses.fields(MetaBuilderConfig)]
    assert names.index("console_mcp") > names.index("console_allowed_origins")


def test_the_capability_is_read_from_an_answer_or_from_its_feature_list():
    assert types_module.CONSOLE_MCP == "console_mcp"
    assert types_module.supports_console_mcp(_capabilities(["hosted_mobs"])) is False
    assert types_module.supports_console_mcp(_capabilities(["hosted_mobs", "console_mcp"])) is True
    assert types_module.supports_console_mcp([]) is False
    assert types_module.supports_console_mcp(("console_mcp",)) is True


def test_the_package_exports_the_capability_and_its_predicate():
    for name in ("CONSOLE_MCP", "supports_console_mcp"):
        assert name in meerkat_meta.__all__
        assert getattr(meerkat_meta, name) is getattr(types_module, name)


def test_the_doors_address_is_the_address_clients_are_given():
    runtime = MetaRuntime(Meta.builder()._config)
    # No gateway is started yet: there is no address to give.
    assert runtime.console_mcp_url is None

    runtime.set_rust_http_base("http://127.0.0.1:4100")
    assert runtime.console_mcp_url == "http://127.0.0.1:4100/console/mcp"

    # A launch that advertised a public address: clients outside this
    # process reach the door there.
    runtime._rust_http_public_base = "https://agents.example.test/meta"
    assert runtime.console_mcp_url == "https://agents.example.test/meta/console/mcp"


def test_the_doors_address_has_one_slash_before_its_path():
    runtime = MetaRuntime(Meta.builder()._config)
    runtime.set_rust_http_base("http://127.0.0.1:4100/")
    assert runtime.console_mcp_url == "http://127.0.0.1:4100/console/mcp"
