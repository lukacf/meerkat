"""Offline Forge identity report. Run python3 -B -m launchkit.compatibility --help.

Read only explicitly supplied installation records and fixed project files.
A startup proof is a prelaunch observation. No process, SDK or provider is
probed, and no match here admits a package or qualifies a state migration.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re
import tomllib

from . import guide_sdk, native_prefix_receipt, pairing, product_distribution, public_meta_runtime
from .runtime_candidates import HEX, MAX_PRODUCT_FILE_BYTES, PRODUCT_TARGETS, VERSION
from .runtime_dependencies import (MAX_INVENTORY_BYTES, RuntimeDependencyError,
    _directory, _file, _unique)
from .runtime_selection import (PRODUCT_SELECTION_FORMAT, MetaToolkitRuntimeTarget,
    RuntimeCandidateTarget, parse_candidate_selection, selected_runtime_marker, selected_runtime_platform)
from .sdk_wheel_integrity import (SUPPORTED_META_VERSIONS, SUPPORTED_ORDINARY_META_VERSIONS,
    SUPPORTED_TOOLKIT_VERSIONS)

ROOT = Path(__file__).resolve().parents[1]
INPUTS = ROOT / "release/forge-release-inputs.json"
# Historical projection from meta-installer-v0.3.1. The wheel pin came from
# launchkit/guide_sdk.py at that commit, before it moved to release inputs.
# Kept apart from selections so a shallow checkout can explain this release.
BASELINE = Path(__file__).with_name("forge_0_3_1.json")
READ_ERRORS = (OSError, RuntimeDependencyError, ValueError, RecursionError)
SDK_VERSIONS = {"meta": SUPPORTED_META_VERSIONS, "toolkit": SUPPORTED_TOOLKIT_VERSIONS}


def _read(path, limit=MAX_INVENTORY_BYTES):
    _directory(path.parent)
    return _file(path, limit)


def _binary_digest(path):
    try:
        # Product prefixes preserve archive modes, including 0755. Stream
        # the bytes using the distribution reader without executing them.
        return product_distribution._ordinary(path.absolute(), MAX_PRODUCT_FILE_BYTES)[0]
    except READ_ERRORS:
        return None


def _document(path, limit=MAX_INVENTORY_BYTES):
    if path is None:
        return {}, None
    try:
        raw = _read(path, limit)
        value = json.loads(raw, object_pairs_hook=_unique)
        if type(value) is dict:
            return value, hashlib.sha256(raw).hexdigest()
    except READ_ERRORS:
        pass
    return {}, None


def _get(value, *keys):
    for key in keys:
        if type(value) is not dict or type(key) is not str:
            return None
        value = value.get(key)
    return value


def _digest(value):
    return value if type(value) is str and HEX.fullmatch(value) else None


def _version(value):
    return value if type(value) is str and len(value) <= 64 and VERSION.fullmatch(value) else None


def _schema(value):
    return value if type(value) is int and value > 0 else None


def _combine(statuses):
    """Missing evidence is inconclusive. A known conflict takes precedence."""
    if "mismatch" in statuses:
        return "mismatch"
    return "unknown" if "unknown" in statuses else "match"


def _match(*pairs):
    return _combine(["unknown" if actual is None or expected is None
        else "match" if actual == expected else "mismatch" for actual, expected in pairs])


def _source_version(path, *section):
    try:
        doc = tomllib.loads(_read(ROOT.parents[1] / path).decode())
        return _version(_get(doc, *section, "version"))
    except READ_ERRORS:
        return None


def _source():
    return {"forge": _source_version("meta/installer/pyproject.toml", "project"),
        "core": _source_version("Cargo.toml", "workspace", "package"),
        "meta": _source_version("meta/crates/meerkat-meta/Cargo.toml", "package"),
        "connect": _source_version("connect/crates/meerkat-connect/Cargo.toml", "package"),
        "toolkit_sdk": _source_version("connect/sdk/python/pyproject.toml", "project"),
        "guide_meta": guide_sdk.SELECTED_VERSION, "guide_core": guide_sdk.declared_core_version(),
        "compiled_team_meta": pairing.agent_team()["version"],
        "compiled_team_wheel_sha256": public_meta_runtime.SDK_WHEEL_SHA256}


def _candidate(value):
    try:
        target = parse_candidate_selection(value)
    except (TypeError, ValueError, KeyError):
        return None
    return None if isinstance(target, RuntimeCandidateTarget) else target


def _selection(value):
    target = _candidate(value)
    if target is None:
        return {"status": "unknown"}
    paired = isinstance(target, MetaToolkitRuntimeTarget)
    result = {"format": value["format"], "platform": selected_runtime_platform(target),
        "catalog_sha256": target.model_catalog.sha256,
        "selection_sha256": native_prefix_receipt.selection_sha256(value)}
    if paired:
        result["assembly_sha256"] = target.assembly.sha256
    else:
        result["gateway_sha256"] = target.gateway.sha256
    for name in ("meta", "toolkit") if paired else ("meta",):
        wheel, pin = getattr(target, name), getattr(target, name + "_wheel")
        versions = SDK_VERSIONS[name] if paired else SUPPORTED_ORDINARY_META_VERSIONS
        result[name] = {"version": wheel.version, "sha256": wheel.sha256,
            "wheel_pin": _match((wheel.distribution, "meerkat-" + name),
                (pin.sha256, wheel.sha256), (pin.size, wheel.size)),
            "reader_version": "supported" if wheel.version in versions else "unsupported"}
    return result


def _asset(pin, program):
    url = _get(pin, "url")
    name = url.rsplit("/", 1)[-1] if type(url) is str else ""
    match = re.match(program + r"-([0-9]+\.[0-9]+\.[0-9]+)-", name)
    return {"version": _version(match[1]) if match else None, "sha256": _digest(_get(pin, "sha256"))}


def _inputs(path, target):
    data, digest = _document(path)
    schema = _schema(data.get("schema_version"))
    result = {"inputs_sha256": digest, "schema": schema, "target": target}
    if schema != 1 or data.get("kind") != "forge-release-inputs":
        return {**result, "status": "unknown"}
    entry = _get(data, "targets", target)
    files = _get(entry, "files")
    client = _asset(_get(files, _get(entry, "guide_sdk")), "meerkat_meta")
    guide = {"meta": _version(_get(data, "guide", "version")),
        "core": _version(_get(data, "guide", "core_version")),
        "gateway": _asset(_get(files, _get(entry, "gateway")), "meta-rpc-gateway"),
        "wheel_version": client["version"], "wheel_sha256": client["sha256"]}
    app = _selection(_get(entry, "selection"))
    app["target_pin"] = _match((app.get("platform"), PRODUCT_TARGETS[target]))
    for name in ("meta", "toolkit"):
        if name in app:
            pin = _get(files, _get(entry, "paths", name + "_wheel"))
            app[name]["file_pin"] = _match((app[name]["sha256"], _digest(_get(pin, "sha256"))))
    if "assembly_sha256" in app:
        # Never open a locator from the inputs. Report the adjacent assembly
        # only if its bytes agree with both declared pins.
        assembly, observed = _document(path.parent / "inputs/product" / target / "assembly.json")
        expected = _digest(_get(files, _get(entry, "paths", "assembly"), "sha256"))
        app["assembly_pin"] = _match((app["assembly_sha256"], expected),
            (observed, expected), (assembly.get("target"), target))
        if app["assembly_pin"] == "match":
            app["gateway"] = {"version": _version(assembly.get("release_version")),
                "sha256": _digest(assembly.get("binary_sha256")),
                "archive_sha256": _digest(assembly.get("archive_sha256")),
                "resources_sha256": _digest(assembly.get("resources_sha256"))}
    provider = _get(entry, "native_programs", "provider", "executable")
    return {**result, "guide": guide, "application": app,
        "ordinary_gateway": _asset(_get(files, _get(entry, "ordinary_gateway")), "meta-rpc-gateway"),
        "provider_adapter": _asset(_get(files, provider), "meerkat-connect")}


def _proof(value):
    source = _get(value, "source")
    if source not in ("meta-toolkit-product", "meta-product"):
        return {"status": "unknown"}
    paired = source == "meta-toolkit-product"
    binary = "toolkit_gateway" if paired else "rpc_gateway"
    platform = value.get("platform")
    result = {"source": source, "version": _version(value.get("version")),
        "platform": platform if platform in PRODUCT_TARGETS.values() else None,
        "gateway_sha256": _digest(_get(value, "binaries", binary, "binary_sha256")),
        "catalog_sha256": _digest(value.get("catalog_sha256"))}
    if paired:
        for name in ("assembly", "archive", "resources", "prefix_inventory"):
            result[name + "_sha256"] = _digest(value.get(name + "_sha256"))
    for name in ("meta", "toolkit") if paired else ("meta",):
        result[name] = {"version": _version(_get(value, "sdk", name, "version")),
            "sha256": _digest(_get(value, "sdk", name, "sha256"))}
    return result


def _compare_proof(proof, selection):
    if not selection.get("format") or not proof.get("source"):
        return "unknown"
    paired = selection["format"] == PRODUCT_SELECTION_FORMAT
    fields = ["platform", "catalog_sha256", "assembly_sha256" if paired else "gateway_sha256"]
    statuses = [selection[key] for key in ("target_pin", "assembly_pin") if key in selection]
    pairs = [(proof["source"], "meta-toolkit-product" if paired else "meta-product"),
        (proof.get("version"), selection["meta"]["version"])]
    pairs.extend((proof.get(key), selection[key]) for key in fields)
    for name in ("meta", "toolkit") if paired else ("meta",):
        sdk = selection[name]
        pairs.extend((_get(proof, name, key), sdk[key]) for key in ("version", "sha256"))
        statuses.extend(sdk[key] for key in ("wheel_pin", "file_pin") if key in sdk)
    if paired and ("assembly_pin" in selection or "gateway" in selection):
        pairs.append((proof.get("gateway_sha256"), _get(selection, "gateway", "sha256")))
        for key in ("archive_sha256", "resources_sha256"):
            pairs.append((proof.get(key), _get(selection, "gateway", key)))
    if paired and not all(proof.get(key) for key in ("gateway_sha256", "archive_sha256",
            "resources_sha256", "prefix_inventory_sha256")):
        statuses.append("unknown")
    return _combine([*statuses, _match(*pairs)])


def _installed(receipt, destination, setup, adapter, gateway):
    record, digest = _document(receipt)
    selected = _selection(record.get("runtime_candidate"))
    installed = _proof(record.get("installed_candidate_runtime_proof"))
    startup = _proof(record.get("startup_candidate_runtime_proof"))
    result = {"receipt_sha256": digest, "package_sha256": _digest(record.get("package_sha256")),
        "receipt_selection": selected, "install_proof": installed, "prelaunch_proof": startup,
        "install_vs_receipt": _compare_proof(installed, selected),
        "prelaunch_vs_receipt": _compare_proof(startup, selected),
        "prelaunch_gateway_vs_install": _match((startup.get("gateway_sha256"), installed.get("gateway_sha256"))),
        "provider_adapter_sha256": _binary_digest(adapter) if adapter else None,
        "live_runtime": "unknown"}
    named = _digest(record.get(native_prefix_receipt.RECEIPT_FIELD))
    if named:
        prefix, observed = _document(receipt.with_name(f"native-prefix-receipt-{named}.json"),
            native_prefix_receipt.MAX_BYTES)
        schema = _schema(prefix.get("schema"))
        result["prefix_inventory"] = {"sha256": observed, "schema": schema,
            "schema_vs_reader": _match((schema, native_prefix_receipt.SCHEMA)),
            "receipt_binding": _match((named, observed),
                (_digest(prefix.get("inventory_sha256")), installed.get("prefix_inventory_sha256")),
                (_digest(prefix.get("runtime_candidate_sha256")), selected.get("selection_sha256")))}
    if setup is not None:
        data, hashed = _document(setup)
        result["application_setup"] = {"schema": _schema(data.get("schema")), "sha256": hashed,
            "input_sha256": _digest(data.get("input_sha256"))}
    if destination is not None:
        deployment, hashed = _document(destination / "deployment.json")
        raw, _ = _document(destination / "runtime-candidate.json")
        disk = _selection(raw)
        candidate = _candidate(raw)
        result["deployment"] = {"schema": _schema(deployment.get("schemaVersion")), "sha256": hashed,
            "version": _version(deployment.get("mobkitVersion")),
            "marker_vs_selection": _match((deployment.get("runtimeCandidate"),
                selected_runtime_marker(candidate) if candidate else None),
                (_version(deployment.get("mobkitVersion")), _get(disk, "meta", "version")))}
        result["disk_selection"] = disk
        result["disk_vs_receipt"] = _match((selected.get("selection_sha256"), disk.get("selection_sha256")))
        if isinstance(candidate, MetaToolkitRuntimeTarget) and gateway is None:
            gateway = destination / ".bin" / ("meerkat-connect-" + candidate.target) / "bin/toolkit_gateway"
    if gateway is not None:
        observed = _binary_digest(gateway)
        result["gateway_on_disk"] = {"sha256": observed,
            "vs_install_proof": _match((observed, installed.get("gateway_sha256"))),
            "vs_prelaunch_proof": _match((observed, startup.get("gateway_sha256")))}
    return result


def report(*, inputs=INPUTS, target="linux-x86_64", receipt=None, destination=None,
        setup=None, adapter=None, gateway=None):
    """Return a JSON-safe projection. Never include arbitrary receipt text or paths."""
    if target not in PRODUCT_TARGETS:
        raise ValueError("Unknown Forge target")
    source = _source()
    release, _ = _document(BASELINE)
    selected = _inputs(inputs, target)
    installed = _installed(receipt, destination, setup, adapter, gateway)
    guide = selected.get("guide", {})
    app = selected.get("application", {})
    checks = {"guide_vs_source": _match((guide.get("meta"), source["guide_meta"]),
            (guide.get("core"), source["guide_core"])),
        "guide_wheel_vs_guide": _match((guide.get("wheel_version"), guide.get("meta"))),
        "guide_gateway_vs_guide": _match((_get(guide, "gateway", "version"), guide.get("meta"))),
        "ordinary_gateway_vs_meta": _match((_get(selected, "ordinary_gateway", "version"),
            _get(app, "meta", "version"))),
        "installed_vs_proposed": _compare_proof(installed["install_proof"], app),
        "installed_vs_release": _compare_proof(installed["install_proof"], release.get("application", {})),
        "adapter_vs_proposed": _match((installed["provider_adapter_sha256"],
            _get(selected, "provider_adapter", "sha256"))),
        "persisted_state_compatibility": "unknown"}
    return {"schema_version": 1, "checks": checks, "source": source,
        "published": release, "proposed": selected, "installed": installed}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__,
        epilog="The published reference is Forge 0.3.1 for Linux x86_64. "
            "Missing or unreadable evidence appears as null or unknown. "
            "A guide_vs_source mismatch blocks packaging with those inputs. "
            "The command reports differences in JSON and exits successfully when the report was printed.")
    parser.add_argument("--inputs", type=Path, default=INPUTS, help="Proposed forge-release-inputs.json")
    parser.add_argument("--target", choices=sorted(PRODUCT_TARGETS), default="linux-x86_64")
    parser.add_argument("--receipt", type=Path, help="Forge deployment receipt.json")
    parser.add_argument("--destination", type=Path, help="Installed team directory, supplied separately")
    parser.add_argument("--gateway", type=Path, help="Explicit application gateway binary (hash only)")
    parser.add_argument("--adapter", type=Path, help="Connect provider executable (hash only)")
    parser.add_argument("--setup", type=Path, help="Persisted Connect application-setup.json")
    print(json.dumps(report(**vars(parser.parse_args(argv))), indent=2))


if __name__ == "__main__":
    main()
