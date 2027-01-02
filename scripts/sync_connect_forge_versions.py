#!/usr/bin/env python3
"""Project Meerkat's version into Connect and Forge at release preparation."""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:
    import tomli as tomllib


ROOT = Path(__file__).resolve().parents[1]
TYPESCRIPT = Path("connect/sdk/typescript")
LOCK = TYPESCRIPT / "package-lock.json"


def project_toml(path, section, name, version):
    """Change only the literal package or project version. Preserve comments and pins."""
    text = path.read_text(encoding="utf-8")
    expected = tomllib.loads(text)
    package = expected[section]
    if package["name"] != name or not isinstance(package["version"], str):
        raise ValueError(f"{path}: expected {name} with a literal {section}.version")
    pattern = rf'(?m)(^\[{section}\][^\n]*\n(?:(?!\[)[^\n]*\n)*?version[ \t]*=[ \t]*")[^"\n]*"'
    updated, count = re.subn(pattern, lambda match: match[1] + version + '"', text)
    expected[section]["version"] = version
    if count != 1 or tomllib.loads(updated) != expected:
        raise ValueError(f"{path}: cannot project {section}.version safely")
    return updated


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def encode(data):
    return json.dumps(data, ensure_ascii=False, indent=2) + "\n"


def project(root, version, links_only=False):
    """Build and validate every edit before writing any of them."""
    edits = {}
    lock = read_json(root / LOCK)
    packages = lock["packages"]
    # These are local file: links. Each SDK can be bumped first in a paired release.
    for directory in ("sdks/typescript", "meta/sdk/typescript"):
        target = read_json(root / directory / "package.json")
        link = packages["../../../" + directory]
        if link["name"] != target["name"]:
            raise ValueError(f"{LOCK}: wrong local package for {directory}")
        link["version"] = target["version"]

    if not links_only:
        workspace = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
        if not version or version != workspace["package"]["version"]:
            raise ValueError("release version disagrees with workspace.package.version")
        if "connect/crates/*" not in workspace["members"]:
            raise ValueError("expected Connect workspace members under connect/crates/*")
        # Connect's renderer and packager read literal package versions.
        crates = sorted((root / "connect/crates").glob("*/Cargo.toml"))
        if not crates:
            raise ValueError("no Connect crates")
        for path in crates:
            edits[path] = project_toml(path, "package", path.parent.name, version)
        for path, name in (
            (root / "connect/sdk/python/pyproject.toml", "meerkat-toolkit"),
            (root / "meta/installer/pyproject.toml", "meta-forge"),
        ):
            edits[path] = project_toml(path, "project", name, version)

        manifest = root / TYPESCRIPT / "package.json"
        toolkit = read_json(manifest)
        for entry in (toolkit, lock, packages[""]):
            if entry["name"] != "@rkat/toolkit":
                raise ValueError("expected @rkat/toolkit in Connect's manifest and lock")
            entry["version"] = version
        edits[manifest] = encode(toolkit)
    edits[root / LOCK] = encode(lock)
    return {path: value for path, value in edits.items() if path.read_text(encoding="utf-8") != value}


def verify_cargo_lock(root, version):
    # Cargo owns lockfile updates during the hook's schema builds.
    lock = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))
    local = {p["name"]: p["version"] for p in lock["package"] if "source" not in p}
    for path in (root / "connect/crates").glob("*/Cargo.toml"):
        if local.get(path.parent.name) != version:
            raise ValueError(f"Cargo.lock: expected {path.parent.name} {version}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", metavar="VERSION")
    mode.add_argument("--check", metavar="VERSION")
    mode.add_argument("--sync-links", action="store_true", help="refresh local SDK versions after a Meta bump")
    args = parser.parse_args()
    try:
        edits = project(ROOT, args.write or args.check, args.sync_links)
        if args.check:
            if edits:
                raise ValueError("version drift in " + ", ".join(str(p.relative_to(ROOT)) for p in edits))
            verify_cargo_lock(ROOT, args.check)
        else:
            for path, content in edits.items():
                path.write_text(content, encoding="utf-8")
                if args.sync_links:
                    # Meta's hook stages the paths reported by the pin writer.
                    print(f"moved in-repo pins in {path.relative_to(ROOT)}")
    except (OSError, KeyError, TypeError, ValueError) as error:
        sys.exit(f"Connect/Forge version sync: {error}")


if __name__ == "__main__":
    main()
