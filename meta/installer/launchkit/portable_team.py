"""Export a fixed, read-only team for a destination-owned Meta runtime."""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys

from .blueprint import Blueprint, parse_blueprint_json
from .capability_requirements import compile_requirements
from .compiler import _fixed_roster, _render_mob_toml


def export_team(value: Blueprint | dict) -> bytes:
    """Emit one complete team declaration without choosing a host or granting access."""
    spec = Blueprint.model_validate(value.model_dump() if isinstance(value, Blueprint) else value)
    if spec.target not in {"mac", "linux"} or spec.acquisition is not None:
        raise ValueError("Portable teams require a local target without a setup helper.")
    # The portable review shows exactly which outputs go to each step.
    # Only the compiler inserts references to other steps and parameters.
    for flow in spec.flows:
        for step in flow.steps:
            if "{{" in step.prompt or "}}" in step.prompt:
                raise ValueError("Portable workflows require plain prompts without double-brace templates.")
    if spec.connections or spec.knowledge.mode != "none":
        raise ValueError("Declare logical service reads instead of MCP or knowledge connections.")
    for item in spec.agent_classes:
        if not item.instances or item.model_auth != "api_key":
            raise ValueError("Portable teams require fixed members without managed model bindings.")
        tools = item.tools
        if not tools.read_only:
            raise ValueError("Every portable team member must declare read_only.")
        if (tools.builtins or tools.shell or tools.workgraph or tools.schedule or tools.workspace
                or tools.notes != "none" or tools.knowledge or tools.mcp or tools.rust_bundles):
            raise ValueError("Portable teams support native memory and declared service reads only.")
    declaration = compile_requirements(spec)
    definition = _render_mob_toml(spec, scoped_connect=False, registry=[], portable=True)
    team = {"schema_version": 1, "definition_toml": definition, "roster": _fixed_roster(spec),
        "edges": [edge.model_dump() for edge in spec.resolved_edges()],
        "entrypoint": spec.topology.entrypoint, "requirements": declaration.model_dump(mode="json")}
    return (json.dumps(team, ensure_ascii=False, sort_keys=True, indent=2) + "\n").encode("utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("blueprint", type=Path)
    args = parser.parse_args()
    try:
        data = export_team(parse_blueprint_json(args.blueprint.read_bytes()))
    except (OSError, ValueError, RecursionError) as error:
        parser.error(str(error))
    sys.stdout.buffer.write(data)


if __name__ == "__main__":
    main()
