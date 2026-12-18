"""Build a reviewed local Excel writer and a host-specific Connect recipe."""
import argparse
import hashlib
import json
from pathlib import Path
import zipfile

HERE = Path(__file__).resolve().parent
SOURCE = ("https://github.com/lukacf/meerkat/tree/integration/connect-forge/"
          "connect/crates/meerkat-connect/examples/workbook")


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def build(root):
    root.mkdir(mode=0o700)
    root = root.resolve(strict=True)
    output = root / "output"
    mirror = root / "mirror"
    output.mkdir(mode=0o700)
    mirror.mkdir(mode=0o700)
    tool = json.loads((HERE / "tool.json").read_bytes())
    script = b"const tool = " + encode(tool) + b";\n"
    script += b"\n".join((HERE / name).read_bytes() for name in ("xlsx.mjs", "save.mjs", "stdio.mjs"))
    description = "Write an Excel spreadsheet (.xlsx) with tabular rows and optional exact numeric column totals."
    manifest = {
        "manifest_version": "0.3", "name": "excel", "version": "1.0.0",
        "description": description, "author": {"name": "Meerkat"},
        "server": {
            "type": "node", "entry_point": "server.mjs",
            "mcp_config": {"command": "node", "args": ["${__dirname}/server.mjs", "${user_config.output}"]},
        },
        "compatibility": {"platforms": ["linux", "darwin"], "runtimes": {"node": ">=22.2.0"}},
        "user_config": {"output": {"type": "string", "title": "Output directory", "required": True}},
    }
    package = root / "excel.mcpb"
    with zipfile.ZipFile(package, "x", allowZip64=False) as archive:
        for name, data in [("manifest.json", encode(manifest)), ("server.mjs", script)]:
            info = zipfile.ZipInfo(name)
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            archive.writestr(info, data)
    pin = digest(package.read_bytes())
    artifact = mirror / f"{pin}.mcpb"
    package.rename(artifact)
    recipe = dict(
        publisher="meerkat", name=manifest["name"], version=manifest["version"],
        description=description, license="MIT OR Apache-2.0", source=SOURCE,
        archive_url=artifact.as_uri(), archive_digest=pin, entrypoint="server.mjs",
        arguments=[str(output)], configuration={"output": str(output)},
        operation=tool["name"], schema_digest=digest(encode(tool["inputSchema"])),
        effect="write", tool="excel_" + tool["name"], duration_ms=600_000,
    )
    data = json.dumps(recipe, sort_keys=True, indent=2).encode()
    (root / "excel.json").write_bytes(data)
    return digest(data), artifact


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="New private working directory")
    pin, archive = build(parser.parse_args().directory)
    print("Local archive", archive)
    print("excel.json SHA-256", pin)
