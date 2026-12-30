"""Export fixed teams with read-only profiles and operator-reviewed proposals."""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys

from .blueprint import Blueprint, parse_blueprint_json
from .capability_requirements import compile_requirements
from .compiler import _fixed_roster, _render_mob_toml


class UnsupportedTeam(ValueError):
    """A public explanation of an unsupported feature, without plan contents."""


def export_team(value: Blueprint | dict) -> bytes:
    """Emit one complete team declaration without choosing a host or granting access."""
    spec = Blueprint.model_validate(value.model_dump() if isinstance(value, Blueprint) else value)
    if spec.target not in {"mac", "linux"} or spec.acquisition is not None:
        raise UnsupportedTeam("Portable teams require a local target without a setup helper.")
    # The portable review shows exactly which outputs go to each step.
    # Only the compiler inserts references to other steps and parameters.
    for flow in spec.flows:
        for step in flow.steps:
            if "{{" in step.prompt or "}}" in step.prompt:
                raise UnsupportedTeam("Portable workflows require plain prompts without double-brace templates.")
    if spec.connections or spec.knowledge.mode != "none":
        raise UnsupportedTeam("Declare logical service reads instead of MCP or knowledge connections.")
    declaration = compile_requirements(spec)
    if any(row.effect != "read" for row in declaration.needs):
        raise UnsupportedTeam("Portable startup requirements support only read operations.")
    publishers = set()
    workflow_members = {step.agent for flow in spec.flows for step in flow.steps}
    version = 1
    for row in declaration.may_request:
        if row.effect == "read":
            continue
        if row.effect != "write" or row.review != "operator":
            raise UnsupportedTeam("Portable requests support only reads and operator-reviewed writes.")
        if row.operation == "build.publish":
            version = max(version, 2)
        else:
            if row.member not in workflow_members:
                raise UnsupportedTeam("Assign a workflow step to each member proposing an operator-reviewed service write.")
            version = 3
        publishers.add(row.member)
    if version == 3 and any(row.operation == "build.publish" and row.effect == "read"
                            for row in (*declaration.needs, *declaration.may_request)):
        raise UnsupportedTeam("Reserve build.publish for operator-reviewed local publication.")
    for item in spec.agent_classes:
        if not item.instances or item.model_auth != "api_key":
            raise UnsupportedTeam("Portable teams require fixed members without managed model bindings.")
        tools = item.tools
        if not tools.read_only and any(identity not in publishers for identity in item.identities()):
            raise UnsupportedTeam("Every member without an operator-reviewed write request must declare read_only.")
        if (tools.builtins or tools.shell or tools.workgraph or tools.schedule or tools.workspace
                or tools.notes != "none" or tools.knowledge or tools.mcp or tools.rust_bundles):
            raise UnsupportedTeam("Portable profiles support native memory and declared service reads only.")
    # Writes require independent operator decisions. Preserve the original
    # declaration alongside the team, but give no member a writable profile.
    runtime = spec
    if publishers:
        projection = spec.model_dump(exclude={"requirements"})
        for item in projection["agent_classes"]:
            item["tools"]["read_only"] = True
        runtime = Blueprint.model_validate(projection)
    definition = _render_mob_toml(runtime, scoped_connect=False, registry=[], portable=True)
    team = {"schema_version": version, "definition_toml": definition, "roster": _fixed_roster(spec),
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
