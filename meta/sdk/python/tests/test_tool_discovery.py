"""Discovery of SDK callback tools.

``register_tool(..., discovery="deferred")`` opts a callback tool into the
member's deferred tool catalog: the gateway sends the tool's definition to
the model only after the model has found the tool and loaded it. Without the
argument the tool is sent with every request, as before, and its wire shape
does not change. The choice crosses the build wire as the tool object's
``discovery`` key; the gateway decides what it means.
"""

import pytest

from meerkat_meta import SessionBuildOptions
from meerkat_meta.identity_first_models import AgentBuildDraft, ExternalToolDef


def test_register_tool_carries_the_discovery_on_the_build_wire():
    options = SessionBuildOptions()
    options.register_tool("weekly_report", lambda args: args, discovery="deferred")
    options.register_tool(
        "monthly_report", lambda args: args, description="Monthly", discovery="deferred"
    )
    assert options.to_dict()["tools"] == [
        {"name": "weekly_report", "discovery": "deferred"},
        {"name": "monthly_report", "description": "Monthly", "discovery": "deferred"},
    ]


def test_a_tool_without_a_discovery_keeps_its_wire_shape():
    options = SessionBuildOptions()
    options.register_tool("plain", lambda args: args)
    options.register_tool("described", lambda args: args, description="Described")
    assert options.to_dict()["tools"] == [
        "plain",
        {"name": "described", "description": "Described"},
    ]

    draft = AgentBuildDraft()
    draft.register_tool("plain", lambda args: args)
    assert draft.to_dict()["external_tools"] == [
        {"name": "plain", "description": "", "input_schema": {"type": "object"}}
    ]


def test_a_discovery_said_as_inline_crosses_as_said():
    options = SessionBuildOptions()
    options.register_tool("said_inline", lambda args: args, discovery="inline")
    assert options.to_dict()["tools"] == [{"name": "said_inline", "discovery": "inline"}]

    draft = AgentBuildDraft()
    draft.register_tool("said_inline", lambda args: args, discovery="inline")
    assert draft.to_dict()["external_tools"][0]["discovery"] == "inline"


def test_the_customizer_draft_round_trips_the_discovery():
    draft = AgentBuildDraft()
    draft.register_tool("weekly_report", lambda args: args, discovery="deferred")
    draft.register_tool("plain", lambda args: args)
    wire = draft.to_dict()["external_tools"]
    assert wire[0] == {
        "name": "weekly_report",
        "description": "",
        "input_schema": {"type": "object"},
        "discovery": "deferred",
    }
    assert "discovery" not in wire[1]
    assert ExternalToolDef.from_dict(wire[0]).discovery == "deferred"
    assert ExternalToolDef.from_dict(wire[1]).discovery is None
    assert AgentBuildDraft.from_dict(draft.to_dict()).external_tools == draft.external_tools


@pytest.mark.parametrize("discovery", ["lazy", "Deferred", "", True, 1])
def test_register_tool_refuses_an_unknown_discovery(discovery):
    with pytest.raises(ValueError):
        SessionBuildOptions().register_tool("report", lambda args: args, discovery=discovery)
    with pytest.raises(ValueError):
        AgentBuildDraft().register_tool("report", lambda args: args, discovery=discovery)
    with pytest.raises(ValueError):
        ExternalToolDef("report", "", {"type": "object"}, discovery=discovery).to_dict()


def test_a_replaced_handler_never_inherits_the_previous_discovery():
    options = SessionBuildOptions()
    options.register_tool("report", lambda args: 1, discovery="deferred")
    options.register_tool("report", lambda args: 2)
    assert options.to_dict()["tools"] == ["report"]

    draft = AgentBuildDraft()
    draft.register_tool("report", lambda args: 1, discovery="deferred")
    draft.register_tool("report", lambda args: 2)
    assert [tool.name for tool in draft.external_tools] == ["report"]
    assert draft.external_tools[0].discovery is None


def test_a_refused_replacement_leaves_the_prior_registration_intact():
    original = lambda args: 1  # noqa: E731
    options = SessionBuildOptions()
    options.register_tool("report", original, discovery="deferred")
    with pytest.raises(ValueError):
        options.register_tool("report", lambda args: 2, discovery="lazy")
    assert options.tool_handlers["report"] is original
    assert options.to_dict()["tools"] == [{"name": "report", "discovery": "deferred"}]

    draft = AgentBuildDraft()
    draft.register_tool("report", original, discovery="deferred")
    with pytest.raises(ValueError):
        draft.register_tool("report", lambda args: 2, discovery="lazy")
    assert draft.tool_handlers["report"] is original
    assert draft.external_tools[0].discovery == "deferred"
