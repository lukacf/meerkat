"""Create an ordinary local Forge target from a launcher-approved artifact catalog.

The caller authenticates the catalog, its platform and SDK/gateway compatibility.
This module neither discovers artifacts nor trusts a digest taken from local bytes.
"""
from __future__ import annotations

from collections.abc import Sequence
import csv
import hashlib
import io
from pathlib import Path
import zipfile
import zlib

from .native_models import model_catalog_context
from .runtime_candidates import (ArtifactFile, CandidateArtifactError, HEX, MAX_BINARY_BYTES,
    MAX_METADATA_BYTES, MAX_PRODUCT_METADATA, PRODUCT_TARGETS, _Inputs)
from .runtime_selection import MetaRuntimeTarget, candidate_selection, selected_runtime_artifacts
from .sdk_wheel_integrity import (MAX_WHEEL_BYTES, MAX_WHEEL_FILES, MAX_WHEEL_TOTAL,
    SUPPORTED_ORDINARY_META_VERSIONS, WheelByteExpectation, read_wheel_members)


# Canonical path relative to the artifact root, then the independently approved SHA-256.
ArtifactPin = tuple[str, str] | list[str]


def _wheel_expectation(content: bytes, wheel: ArtifactFile, version: str) -> WheelByteExpectation:
    """Inventory an already hash-checked wheel. The normal reader checks RECORD and metadata."""
    with zipfile.ZipFile(io.BytesIO(content)) as archive:
        entries = archive.infolist()
        if len(entries) > MAX_WHEEL_FILES or any(
                item.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED) for item in entries):
            raise CandidateArtifactError("The ordinary Meta wheel exceeds its supported ZIP format.")
        names = [item.filename for item in entries]
    values = read_wheel_members(content, expected_names=names, max_file_bytes=MAX_WHEEL_BYTES,
        max_total_bytes=MAX_WHEEL_TOTAL, max_files=MAX_WHEEL_FILES)
    prefix = f"meerkat_meta-{version}.dist-info/"
    payload, metadata = [], []
    for name, value in sorted(values.items()):
        if name == prefix + "RECORD":
            continue
        rows = metadata if name.startswith(prefix) else payload
        rows.append((name.removeprefix(prefix), hashlib.sha256(value).hexdigest(), len(value)))
    return WheelByteExpectation("meerkat-meta", version, wheel.sha256, wheel.size, tuple(payload), tuple(metadata))


def select_meta_runtime(artifact_root: Path, *, target: str, version: str, gateway: ArtifactPin,
        meta_wheel: ArtifactPin, model_catalog: ArtifactPin, dependency_requirements: ArtifactPin,
        dependency_wheels: Sequence[ArtifactPin]) -> MetaRuntimeTarget:
    """Return a checked target for a synchronous META_FORGE_APPLICATION_HOST_FACTORY.

    Each pin is a (relative path, SHA-256) pair from the host's approved catalog.
    Keep the root and the selected files available for Build, Install and Start.
    The host owns provenance and compatibility. This checks byte identity
    without running the selected SDK or gateway.
    """
    if type(target) is not str or target not in PRODUCT_TARGETS:
        raise CandidateArtifactError("Select a supported ordinary Meta target.")
    if type(version) is not str or version not in SUPPORTED_ORDINARY_META_VERSIONS:
        raise CandidateArtifactError("Select a supported ordinary Meta SDK version.")
    if type(dependency_wheels) not in (tuple, list) or not 0 < len(dependency_wheels) <= 256:
        raise CandidateArtifactError("Select a bounded nonempty offline dependency batch.")
    try:
        inputs = _Inputs(artifact_root)
        paths = set()

        def artifact(pin, limit):
            if (type(pin) not in (tuple, list) or len(pin) != 2 or type(pin[0]) is not str
                    or type(pin[1]) is not str or not HEX.fullmatch(pin[1])):
                raise CandidateArtifactError("Each ordinary artifact needs its path and approved SHA-256.")
            name, sha256 = pin
            relative = Path(name)
            if (not relative.parts or relative.is_absolute() or relative.as_posix() != name
                    or ".." in relative.parts or name in paths):
                raise CandidateArtifactError("Select each ordinary artifact once by its canonical relative path.")
            paths.add(name)
            path = inputs.root / relative
            # Size is an observation. The product reader below verifies every
            # file against its approved digest before this selection escapes.
            with inputs.open(path, limit) as (_, info):
                return ArtifactFile(path, info.st_size, sha256)

        wheel = artifact(meta_wheel, MAX_WHEEL_BYTES)
        if wheel.path.name != f"meerkat_meta-{version}-py3-none-any.whl":
            raise CandidateArtifactError("Keep the selected Meta wheel's original distribution and version name.")
        content = inputs.read_product(wheel, MAX_WHEEL_BYTES)
        selected = MetaRuntimeTarget(artifact_root=inputs.root, target=target, meta_wheel=wheel,
            meta=_wheel_expectation(content, wheel, version),
            gateway=artifact(gateway, MAX_BINARY_BYTES),
            model_catalog=artifact(model_catalog, MAX_PRODUCT_METADATA),
            dependency_requirements=artifact(dependency_requirements, MAX_METADATA_BYTES),
            dependency_wheels=tuple(artifact(pin, MAX_WHEEL_BYTES) for pin in dependency_wheels))
        verified = selected_runtime_artifacts(selected)
        candidate_selection(selected, verified_artifacts=verified)
        catalog = model_catalog_context(runtime_target=selected, verified_artifacts=verified)
        if not catalog["models"]:
            raise CandidateArtifactError("The selected ordinary Meta catalog has no models.")
        inputs.finish()
        return selected
    except CandidateArtifactError:
        raise
    except (OSError, TypeError, ValueError, KeyError, EOFError, csv.Error, zipfile.BadZipFile,
            zlib.error, NotImplementedError, RecursionError) as error:
        raise CandidateArtifactError("An approved ordinary Meta artifact is missing or invalid.") from error
