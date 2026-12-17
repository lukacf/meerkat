# Declare what a member needs

[This blueprint](blueprint.json) requires access to channel history before
`researcher:main` starts. The member can also ask an operator to review a
request to read project documents later. Neither declaration grants access.

Each entry under `requirements` names one exact initial member. Use `needs`
for startup prerequisites and `may_request` for later requests. Both lists
use the `service_connector` role, one dotted operation, one logical resource
and a short purpose identifier per row. Choose `read`, `write`, `destructive`
or `device_actuation` as the expected effect. Read-only members can only
declare `read`. Later requests require `"review": "operator"`. Declare an
operation and resource once per member across both lists.

From `meta/installer`, use Forge's Python environment to export the declaration
without starting Forge, choosing a provider or calling a model.

```sh
python - <<'PY'
from pathlib import Path
from launchkit.blueprint import parse_blueprint_json
from launchkit.capability_requirements import compile_requirements

source = Path("examples/capability-requirements/blueprint.json")
declaration = compile_requirements(parse_blueprint_json(source.read_bytes()))
print(declaration.model_dump_json(indent=2))
PY
```

With Forge running, `meta-forge plan validate examples/capability-requirements/blueprint.json --json`
returns the same declaration in `result.resolved.requirements`.

For a fixed local team with read-only profiles, [export the complete team
definition](portable.md) and supply it to a compatible Rust host.

The current deployment ZIP targets cannot resolve these declarations, so Forge
keeps the plan reviewable and refuses to package it. A compatible destination
would need to resolve each resource locally, verify the operation and effect
against its adapter, apply current policy and obtain any necessary approvals.
Keep adapter versions, account details, credentials and decisions on that
host. Publishing an agent frontend requires separate host configuration.

For a destination that links Connect, the [software planning interface](../../../../connect/crates/meerkat-connect/PROVISIONING.md#when-a-colony-needs-tools)
can look for candidates before a session exists. The
[studio example](../../../../connect/crates/meerkat-connect/tests/provisioning/studio.json)
separates a producer's startup read from an optional request to publish.
The Guide checks the exported declaration against this same fixture in
the shared source checkout.
