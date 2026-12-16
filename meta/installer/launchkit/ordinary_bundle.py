"""Offline, host-approved input for a local Forge Guide and ordinary Meta team.

The host approves one manifest digest independently, including the provenance
and compatibility of its pins. Neither reading nor copying a bundle grants that
approval. Only make_host publishes a Guide selection, before server import.
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass
import hashlib
from importlib import metadata
from importlib.util import find_spec
import os
from pathlib import Path
import re
import shutil
import tomllib

from . import bootstrap, guide_sdk
from .meta_host_startup import ExactFile, _path, _private_parent
from .meta_runtime_selection import select_meta_runtime
from .runtime_candidates import (CandidateArtifactError, HEX, MAX_METADATA_BYTES,
    MetaRuntimeTarget, PRODUCT_TARGETS, _Inputs)

MANIFEST_ENV = "META_FORGE_ORDINARY_MANIFEST"
SHA256_ENV = "META_FORGE_ORDINARY_MANIFEST_SHA256"
# templates_v2/app.py checks for MCP. The authenticated local Console in
# templates_v2/console_auth.py uses the other four. The approved product
# supplies their versions, independently of the public HOST_REQUIREMENTS.
_HOST_PACKAGES = {"mcp", "httpx", "starlette", "uvicorn", "pyjwt"}
_APPLICATION_FIELDS = {"target", "version", "gateway", "meta_wheel", "model_catalog",
    "dependency_requirements", "dependency_wheels"}


@dataclass(frozen=True)
class _Bundle:
    target: MetaRuntimeTarget
    guide: bootstrap.SelectedGuideRuntime
    manifest: bytes


def _manifest(content):
    try:
        data = tomllib.loads(content.decode("utf-8"))
    except (ValueError, RecursionError):
        raise CandidateArtifactError("The ordinary Meta manifest needs valid UTF-8 TOML.") from None
    if (data.keys() != {"artifact_root", "source_commit", "application"}
            or type(data["application"]) is not dict or data["application"].keys() != _APPLICATION_FIELDS):
        raise CandidateArtifactError("Select only the required ordinary Meta manifest fields.")
    root, commit, app = data["artifact_root"], data["source_commit"], data["application"]
    if (type(root) is not str or not Path(root).parts or Path(root).is_absolute()
            or Path(root).as_posix() != root or ".." in Path(root).parts
            or any(ord(c) < 32 or c in "\\:" for c in root)):
        raise CandidateArtifactError("artifact_root must name a canonical directory below the manifest.")
    if type(commit) is not str or not re.fullmatch("[0-9a-f]{40}", commit):
        raise CandidateArtifactError("Select the exact Meta and Core source commit.")
    if type(app["target"]) is not str or PRODUCT_TARGETS.get(app["target"]) != bootstrap.platform_target():
        raise CandidateArtifactError("Select an ordinary Meta bundle for this host platform.")
    if app["version"] != guide_sdk.declared_core_version():
        raise CandidateArtifactError("Select the Guide's exact Meta and Core version.")
    return root, commit, app


def _check_guide_sdk(target):
    """Match Forge's already installed SDK to the approved wheel without importing it."""
    try:
        installed = metadata.version(guide_sdk.DISTRIBUTION)
    except metadata.PackageNotFoundError:
        installed = None
    spec = find_spec("meerkat_meta")
    if installed != target.meta.version or spec is None or not spec.origin:
        raise CandidateArtifactError("Install the selected Guide SDK in Forge's Python environment.")
    package = Path(spec.origin).parent
    expected = {name: (digest, size) for name, digest, size in target.meta.source_payload}
    refusal = "The Guide SDK source files differ from the approved Meta wheel."
    if (Path(spec.origin) != package / "__init__.py" or package.name != "meerkat_meta"
            or package.is_symlink() or "meerkat_meta/__init__.py" not in expected):
        raise CandidateArtifactError(refusal)
    for path in package.rglob("*"):
        if path.is_symlink():
            raise CandidateArtifactError(refusal)
        if path.is_dir() or path.parent.name == "__pycache__" and path.suffix == ".pyc":
            continue
        pin = expected.pop(path.relative_to(package.parent).as_posix(), None)
        if not pin or not path.is_file() or path.stat().st_size != pin[1]:
            raise CandidateArtifactError(refusal)
        with path.open("rb") as stream:
            if hashlib.sha256(stream.read(pin[1] + 1)).hexdigest() != pin[0]:
                raise CandidateArtifactError(refusal)
    if expected:
        raise CandidateArtifactError(refusal)


def verify(manifest: Path, sha256: str) -> _Bundle:
    """Read and check a fresh selection. Never cache a previous verification."""
    if type(sha256) is not str or not HEX.fullmatch(sha256):
        raise CandidateArtifactError("Supply the independently approved manifest SHA-256.")
    manifest = _path(manifest)
    _private_parent(manifest)
    inputs = _Inputs(manifest.parent)
    _, content = inputs.read(manifest, sha256, MAX_METADATA_BYTES)
    root, commit, app = _manifest(content)
    target = select_meta_runtime(manifest.parent / root, **app)
    # select_meta_runtime has already matched each wheel filename to its
    # METADATA, hash and exact requirements pin.
    names = {item.path.name.partition("-")[0].lower() for item in target.dependency_wheels}
    missing = _HOST_PACKAGES - names
    if missing:
        raise CandidateArtifactError("Add the missing local host wheels for " + ", ".join(sorted(missing)) + ".")
    _check_guide_sdk(target)
    guide = bootstrap.SelectedGuideRuntime(
        gateway=ExactFile(target.gateway.path, target.gateway.sha256),
        version=target.meta.version, core_version=target.meta.version,
        meta_source=commit, core_source=commit)
    inputs.finish()
    return _Bundle(target, guide, content)


def make_host() -> MetaRuntimeTarget:
    """Synchronous, explicit META_FORGE_APPLICATION_HOST_FACTORY entry point."""
    path = os.environ.get(MANIFEST_ENV)
    if not path or str(Path(path)) != path:
        raise CandidateArtifactError(f"Set {MANIFEST_ENV} to the absolute approved TOML path.")
    bundle = verify(Path(path), os.environ.get(SHA256_ENV, ""))
    bootstrap.configure_selected_guide_runtime(bundle.guide)
    return bundle.target


def pack(manifest: Path, sha256: str, output: Path) -> _Bundle:
    """Copy only the approved files and recheck the result against the original pin."""
    bundle = verify(manifest, sha256)
    target = bundle.target
    inputs = _Inputs(target.artifact_root)
    output = _path(output, fresh=True)
    _private_parent(output)
    output.mkdir(mode=0o700)
    try:
        for item in (target.gateway, target.meta_wheel, target.model_catalog,
                target.dependency_requirements, *target.dependency_wheels):
            relative = item.path.relative_to(manifest.parent)
            directory = output
            for part in relative.parent.parts:
                directory = directory / part
                directory.mkdir(mode=0o700, exist_ok=True)
            destination = directory / relative.name
            with inputs.open(item.path, item.size) as (source, _), destination.open("xb") as stream:
                remaining = item.size
                while remaining:
                    chunk = source.read(min(remaining, 1024 * 1024))
                    if not chunk:
                        raise CandidateArtifactError("An ordinary Meta artifact changed during packing.")
                    stream.write(chunk)
                    remaining -= len(chunk)
            destination.chmod(0o700 if item == target.gateway else 0o600)
        copied = output / "approved.toml"
        with copied.open("xb") as stream:
            stream.write(bundle.manifest)
        copied.chmod(0o600)
        return verify(copied, sha256)
    except BaseException:
        shutil.rmtree(output)
        raise


def main(argv=None):
    parser = argparse.ArgumentParser(description="Check or copy an approved local Forge runtime offline.")
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("verify", "pack"):
        command = commands.add_parser(name)
        command.add_argument("manifest", type=Path, help="Absolute path to the approved TOML")
        command.add_argument("--sha256", required=True, help="Independently approved manifest SHA-256")
        if name == "pack":
            command.add_argument("--output", type=Path, required=True, help="Absolute path to a new bundle")
    args = parser.parse_args(argv)
    try:
        bundle = (pack(args.manifest, args.sha256, args.output) if args.command == "pack"
            else verify(args.manifest, args.sha256))
    except (OSError, ValueError, bootstrap.GatewayInstallError) as error:
        parser.error(str(error))
    print(f"Verified Meta {bundle.guide.version} for {bundle.target.target} at {bundle.guide.meta_source}")


if __name__ == "__main__":
    main()
