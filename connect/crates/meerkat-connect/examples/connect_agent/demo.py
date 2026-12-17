"""Prepare the two local Connect fixtures for an interactive agent session."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys

GENERATOR = Path(__file__).resolve().parents[2] / "tests/provisioning/fixtures/generate.py"


def prepare(root, *, numbers=()):
    root = root.resolve()
    root.mkdir(mode=0o700)
    subprocess.run([sys.executable, "-I", "-B", GENERATOR, root, *map(str, numbers)], check=True, timeout=20)
    mirror = root / "mirror"
    mirror.mkdir(mode=0o700)
    pins = {}
    for service in ("slack", "excel"):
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
                      archive_url=f"https://example.org/{service}/releases/{service}.mcpb",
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
