"""Prepare the two local Connect fixtures for an interactive agent session."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys

GENERATOR = Path(__file__).resolve().parents[2] / "tests/provisioning/fixtures/generate.py"


def prepare(root, *, numbers=(), report=False, history_only=False):
    root = root.resolve()
    mirror = root / "mirror"
    pins = {}
    inputs = [sys.executable, "-I", "-B", GENERATOR, root]
    if history_only:
        root.mkdir(mode=0o700)
        mirror.mkdir(mode=0o700)
        (root / "output").mkdir(mode=0o700)
        inputs.append("--history")
    elif report:
        builder = Path(__file__).resolve().parents[1] / "workbook/package.py"
        subprocess.run([sys.executable, "-I", "-B", builder, root], check=True, timeout=20)
        inputs.append("--history")
    else:
        root.mkdir(mode=0o700)
        mirror.mkdir(mode=0o700)
    subprocess.run([*inputs, *map(str, numbers)], check=True, timeout=20)
    for service in (("slack",) if history_only else ("slack", "excel")):
        if report and service == "excel":
            pins[service] = hashlib.sha256((root / "excel.json").read_bytes()).hexdigest()
            continue
        base = root / service
        package = json.loads((base / "package.json").read_bytes())
        activation = json.loads((base / "activation.json").read_bytes())
        operation, = activation["exports"][0]["operations"]
        source = activation["components"][0]["source"]
        digest = source["content_digest"]
        archive = (base / "artifact.mcpb").read_bytes()
        if hashlib.sha256(archive).hexdigest() != digest:
            raise ValueError("Generated fixture changed")
        (mirror / f"{digest}.mcpb").write_bytes(archive)
        recipe = dict(publisher="fixture", name=service, version="1.0.0",
                      description=f"{service.title()} fixture. " + package["description"],
                      license="fixture-only", source=f"https://example.org/{service}/releases",
                      archive_url=((mirror / f"{digest}.mcpb").as_uri() if report or history_only else
                                   f"https://example.org/{service}/releases/{service}.mcpb"),
                      archive_digest=digest, entrypoint="server.mjs",
                      arguments=source["entrypoint"]["arguments"],
                      configuration=json.loads((base / "configuration.json").read_bytes()),
                      operation=operation["id"], schema_digest=operation["schema_digest"],
                      effect=operation["declared_effect"], tool=service + "_" + operation["id"],
                      duration_ms=600_000)
        data = json.dumps(recipe, sort_keys=True, indent=2).encode()
        (root / f"{service}.json").write_bytes(data)
        pins[service] = hashlib.sha256(data).hexdigest()
    return pins


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Usage: python3 demo.py NEW_PRIVATE_DIRECTORY")
    for service, digest in prepare(Path(sys.argv[1])).items():
        print(f"{service}.json  {digest}")
