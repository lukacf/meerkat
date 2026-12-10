"""Build the Meta Python test gateway and print only the executable Cargo reported."""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


MANIFEST = Path(__file__).resolve().parents[3] / "crates" / "meerkat-meta" / "Cargo.toml"


def build_gateway(cargo: list[str]) -> Path:
    # Keep Cargo diagnostics on stderr. Do not trust even a complete artifact
    # message before the build exits successfully, or keep the whole log in RAM.
    with tempfile.TemporaryFile(mode="w+", encoding="utf-8") as messages:
        subprocess.run(
            [*cargo, "build", "-p", "meerkat-meta", "--bin", "rpc_gateway", "--locked",
             "--message-format=json-render-diagnostics"],
            stdout=messages, check=True,
        )
        messages.seek(0)
        executables = []
        for line in messages:
            msg = json.loads(line)
            if msg.get("reason") != "compiler-artifact":
                continue
            target = msg["target"]
            if (target["name"] == "rpc_gateway" and target["kind"] == ["bin"]
                    and msg["profile"]["test"] is False
                    and Path(msg["manifest_path"]).resolve() == MANIFEST
                    and msg["executable"] is not None):
                executables.append(Path(msg["executable"]))

    if len(executables) != 1:
        raise ValueError(f"expected one rpc_gateway executable from Cargo, got {len(executables)}")
    path = executables[0]
    if not path.is_absolute() or not path.is_file() or not os.access(path, os.X_OK):
        raise ValueError(f"Cargo did not report an absolute executable file: {path}")
    return path.resolve(strict=True)


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit("usage: built_gateway.py <repository Cargo wrapper> [wrapper arguments ...]")
    try:
        print(build_gateway(sys.argv[1:]))
    except subprocess.CalledProcessError as error:
        sys.exit(f"gateway build failed (exit {error.returncode})")
    except (OSError, ValueError) as error:
        sys.exit(str(error))
