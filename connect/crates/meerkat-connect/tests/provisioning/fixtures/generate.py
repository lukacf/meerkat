"""Generate local-only, self-contained MCPB inputs in a fresh private test directory."""

import hashlib
import json
import os
from pathlib import Path
import sys
import zipfile

HERE = Path(__file__).resolve().parent
TEMPLATE = HERE.parents[3] / "toolkit-package/tests/fixtures/node-install"
VERSION = "1.0.0"


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def generate(root, service, operation, description, argument, schema, effect, config, *, messages=None):
    destination = root / service
    destination.mkdir(mode=0o700)
    tool = {
        "name": operation,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": {argument: schema},
            "required": [argument],
            "additionalProperties": False,
        },
        "annotations": {"readOnlyHint": effect == "read", "openWorldHint": False},
    }
    # Only fixed test sources and public schemas enter the archive. The host
    # supplies the output directory separately through the reviewed configuration.
    script = b"const tool = " + encode(tool) + b";\n"
    if messages is not None:
        script += b"const messages = " + encode(messages) + b";\n"
    shared = HERE.parents[2] / "examples/workbook"
    if service == "excel":
        script += (shared / "xlsx.mjs").read_bytes()
    implementation = (HERE / f"{service}.mjs").read_bytes()
    if service == "slack" and schema.get("enum") == ["launch"]:
        # Destination arguments use stable IDs. Retain the exact historical
        # archive for standalone exercises using the display name #launch.
        implementation = implementation.replace(b'"#launch"', b'"launch"')
    script += implementation + (shared / "stdio.mjs").read_bytes()
    manifest = {
        "manifest_version": "0.3",
        "name": service,
        "version": VERSION,
        "description": description,
        "author": {"name": "Local test fixture"},
        "server": {
            "type": "node",
            "entry_point": "server.mjs",
            "mcp_config": {
                "command": "node",
                "args": ["${__dirname}/server.mjs"] + ["${user_config." + key + "}" for key in config],
            },
        },
        "compatibility": {"platforms": ["linux", "darwin"], "runtimes": {"node": ">=22.2.0"}},
        "user_config": {key: {"type": "string", "title": key, "required": True} for key in config},
    }
    artifact = destination / "artifact.mcpb"
    with zipfile.ZipFile(artifact, "x", allowZip64=False) as archive:
        for name, data in [("manifest.json", encode(manifest)), ("server.mjs", script)]:
            # Stable timestamps and modes keep the archive digest repeatable.
            info = zipfile.ZipInfo(name)
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            archive.writestr(info, data)

    package = json.loads((TEMPLATE / "package.json").read_bytes())
    package["identity"].update(name=service, version=VERSION)
    package.update(display_name=f"Local {service.title()} fixture", description=description)
    source = f"https://example.invalid/fixtures/{service}"
    package["provenance"].update(source=source, source_revision=digest(script))
    package["strategies"][0].update(sources=[source], instructions="Use the approved local MCPB.")
    package["known_exports"][0]["description"] = description
    activation = json.loads((TEMPLATE / "activation.json").read_bytes())
    activation.update(package=package["identity"], package_content_digest=digest(encode(package)))
    activation["configuration"]["content_digest"] = digest(encode(config))
    activation["policy"]["content_digest"] = digest(encode({"operation": operation, "effect": effect}))
    component = activation["components"][0]
    component.update(id=service, version=VERSION)
    component["source"].update(
        location=artifact.as_uri(),
        content_digest=digest(artifact.read_bytes()),
        dependencies={"kind": "self_contained"},
        entrypoint={"executable": "server.mjs", "arguments": list(config.values())},
    )
    export = activation["exports"][0]
    export["components"] = [service]
    export["operations"][0].update(
        id=operation, schema_digest=digest(encode(tool["inputSchema"])),
        declared_effect=effect, required_authority=[effect],
    )
    activation["portable_mcp_entries"] = [
        {"name": service, "component": service, "operation_tools": {operation: operation}}
    ]
    for name, value in [("package", package), ("activation", activation), ("configuration", config)]:
        (destination / f"{name}.json").write_bytes(encode(value))


def main(root, numbers, *, history_only=False, channel_id=False):
    if len(numbers) != (6 if history_only else 3) or any(abs(n) > 1_000_000 for n in numbers):
        raise ValueError("Unexpected fixture numbers")
    if not root.is_absolute() or not root.is_dir() or root.is_symlink():
        raise ValueError("Expected an absolute test directory")
    root = root.resolve()
    if root.stat().st_uid != os.getuid() or root.stat().st_mode & 0o077:
        raise ValueError("Expected a private test directory")
    if channel_id:
        generate(root, "slack", "channel_history", "Read three fixture messages from launch.",
                 "channel", {"type": "string", "enum": ["launch"]}, "read", {}, messages=list(map(str, numbers)))
        return
    if history_only:
        a, b, c, d, e, f = numbers
        generate(
            root, "slack", "channel_history", "Read the Slack messages in #launch in order.",
            "channel", {"type": "string", "enum": ["#launch"]}, "read", {},
            messages=[f"Morning: {a} and {b}.", "No further updates yet.",
                      f"Correction: {c}", f"Afternoon: {d}, {e}", f"Final count: {f}."],
        )
        return
    output = root / "output"
    output.mkdir(mode=0o700)
    generate(
        root, "slack", "channel_history", "Read three fixture messages from #launch.",
        "channel", {"type": "string", "enum": ["#launch"]}, "read", {}, messages=list(map(str, numbers)),
    )
    generate(
        root, "excel", "create_workbook", "Create launch.xlsx with three numbers and their sum.",
        "values", {
            "type": "array", "minItems": 3, "maxItems": 3,
            "items": {"type": "integer", "minimum": -1000000, "maximum": 1000000},
        }, "write", {"output": str(output)},
    )


if __name__ == "__main__":
    history = sys.argv[2:3] == ["--history"]
    channel_id = sys.argv[2:3] == ["--channel-id"]
    args = sys.argv[3:] if history or channel_id else sys.argv[2:]
    main(Path(sys.argv[1]), [int(n) for n in args] or [12, 18, 24], history_only=history, channel_id=channel_id)
