#!/usr/bin/env python3
"""Check Connect's downstream Cargo graphs without unifying test features."""
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[2]


def tree(*options: str) -> dict[str, set[str]]:
    result = subprocess.run(
        [
            "./scripts/repo-cargo", "tree", "--locked", "-p", "meerkat-connect",
            "--edges", "normal,build", "--prefix", "none", "--format", "{p}|{f}",
            *options,
        ],
        check=True, cwd=ROOT, text=True, stdout=subprocess.PIPE,
    )
    graph: dict[str, set[str]] = {}
    for line in result.stdout.splitlines():
        package, features = line.removesuffix(" (*)").rsplit("|", 1)
        graph.setdefault(package.split()[0], set()).update(filter(None, features.split(",")))
    return graph


def check() -> None:
    for feature in ("embedded", "mcp-host", "local-mcpb", "local-live", "remote-mcpb", "agent-host", "agent-cli", "connector-research", "meta-host", "colony-host", "default", "console"):
        options = [] if feature == "default" else ["--no-default-features"]
        if feature not in ("embedded", "default"):
            options.extend(["--features", feature])
        graph = tree(*options)
        setup = feature in ("default", "console")
        for name in ("meerkat-connect", "meerkat-toolkit"):
            if name not in graph or ("setup" in graph[name]) != setup:
                raise SystemExit(f"{feature} has unexpected {name} features {graph.get(name)}")
        if feature == "default" and not {"cli", "agent-cli"} <= graph["meerkat-connect"]:
            raise SystemExit("Default Connect must still build the standalone CLI")
        if setup:
            continue

        required = {"meerkat-core"}
        forbidden = {"toolkit-catalog", "toolkit-mobkit"}
        if feature in ("meta-host", "colony-host"):
            required.update({"meerkat-meta", "meerkat-mcp"})
            if feature == "colony-host":
                required.add("meerkat-runtime")
                if "cli" in graph["meerkat-connect"] or "test-support" in graph["meerkat"]:
                    raise SystemExit("The colony host must run without Connect CLI or Core test support")
        else:
            forbidden.update({"meerkat-meta", "toolkit-store"})
            if feature in ("agent-host", "agent-cli"):
                required.add("meerkat")
                if "test-support" in graph.get("meerkat", set()):
                    raise SystemExit(f"{feature} must run without Core test support")
                if ("agent-cli" in graph["meerkat-connect"]) != (feature == "agent-cli"):
                    raise SystemExit(f"{feature} has unexpected terminal features")
            if feature in ("local-live", "remote-mcpb", "agent-host", "agent-cli"):
                required.add("meerkat-runtime")
            else:
                forbidden.add("meerkat-runtime")
            if feature != "embedded":
                required.add("meerkat-mcp")
            else:
                forbidden.add("meerkat-mcp")
        missing = required.difference(graph)
        unexpected = forbidden.intersection(graph)
        if missing or unexpected:
            raise SystemExit(
                f"{feature} missing packages {sorted(missing)}, unexpected packages {sorted(unexpected)}"
            )
    print("Verified embedded, MCP, provisioning, research, standalone agent, Meta, colony, default CLI and console dependency graphs.")


if __name__ == "__main__":
    check()
