"""What one Forge package pairs.

A packaged Forge runs its own agents on one Meta release, compiles agent teams
onto a published Meta release, and carries one application runtime. The
packager writes those facts once into the package manifest, as its `pairing`
record. Verification recomputes the record from the manifest's own bindings
and from the code beside it, and a difference is refused in one sentence that
names both sides.

The record selects nothing. Every file it names is selected and pinned
elsewhere in the manifest; the record says, in one place and without starting
anything, which releases those selections add up to.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import tomllib

from . import distribution as legacy
from . import guide_sdk

VERSION = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+")
# What an installed distribution's version may look like in a refusal.
INSTALLED_VERSION = re.compile(r"[0-9A-Za-z][0-9A-Za-z.+!_-]{0,63}")
TOOLKIT_DISTRIBUTION = "meerkat-toolkit"
# The members whose Meta release may differ from the guide's. Each is named in
# the record's `trailing` list while it does.
MAY_TRAIL = ("agent_team", "application")
FRESH_PACKAGE = "Unpack one complete Forge package into a new folder."
PREPARE_AGAIN = ("Run bash start.sh again in this folder. If this line returns, move .venv to another name "
    "and run it once more.")


def forge_version(root):
    """The Forge release of the code under root: its pyproject.toml's version."""
    try:
        value = tomllib.loads(legacy._read(root / "pyproject.toml").decode())["project"]["version"]
    except (KeyError, TypeError, ValueError, UnicodeError):
        value = None
    if type(value) is not str or VERSION.fullmatch(value) is None:
        raise legacy.DistributionError("The Forge version in pyproject.toml is invalid.")
    return value


def agent_team():
    """The published Meta release that agent teams compiled by this code install."""
    from . import public_meta_runtime

    return {"sdk": public_meta_runtime.SDK_DISTRIBUTION, "version": public_meta_runtime.VERSION,
            "release": public_meta_runtime.RELEASE_URL}


def record(*, forge, guide, application, native_programs):
    """The record of one package, from its selections and from this code.

    guide holds version, core_version and gateway_sha256 of the selected
    guide runtime; application the selected application runtime;
    native_programs the name and SHA-256 of each supplemental program by
    role.
    """
    value = {"forge": forge, "guide": {"sdk": guide_sdk.DISTRIBUTION, **guide}, "agent_team": agent_team(),
        "application": application, "native_programs": native_programs}
    value["trailing"] = [name for name in MAY_TRAIL if value[name]["version"] != value["guide"]["version"]]
    return value


def require_guide_release(root, guide):
    """Refuse a package that carries the guide of another release than this code's.

    Only a well-formed other version is answered here, so that a package of
    another release is told so before any of its files is read. A guide entry
    this cannot read is left to the manifest's own checks.
    """
    selected = guide_sdk.declared_core_version()
    carried = guide.get("version") if type(guide) is dict else None
    if type(carried) is str and VERSION.fullmatch(carried) and carried != selected:
        raise legacy.PairingRefusal(
            f"This Forge {forge_version(root)} runs its guide on Meta {selected}; this package carries the "
            f"guide of Meta {carried}. " + FRESH_PACKAGE)


def require_ordinary_release(carried, application):
    """Refuse an ordinary gateway of another Meta release than the application's SDK."""
    if carried != application:
        raise legacy.PairingRefusal(
            f"The Meta gateway this package carries for applications is of Meta {_shown(carried)}; the "
            f"application Meta SDK beside it is Meta {_shown(application)}. " + FRESH_PACKAGE)


def require_record(recorded, expected):
    """Refuse a record that is not the one this package and this code add up to."""
    forge = expected["forge"]
    if type(recorded) is not dict or recorded.keys() != expected.keys():
        raise legacy.PairingRefusal(
            f"This package has no pairing record that this Forge {forge} can read. " + FRESH_PACKAGE)
    if recorded["forge"] != forge:
        raise legacy.PairingRefusal(
            f"This package is recorded as Forge {_shown(recorded['forge'])}; the code in this folder is "
            f"Forge {forge}. " + FRESH_PACKAGE)
    if _version(recorded["agent_team"]) != expected["agent_team"]["version"]:
        raise legacy.PairingRefusal(
            f"This Forge {forge} compiles agent teams onto Meta {expected['agent_team']['version']}; this "
            f"package is recorded with Meta {_version(recorded['agent_team'])} for agent teams. " + FRESH_PACKAGE)
    for name, label in (("guide", "guide runtime"), ("agent_team", "agent team runtime"),
            ("application", "application runtime"), ("native_programs", "native programs"),
            ("trailing", "list of trailing runtimes")):
        if recorded[name] != expected[name]:
            raise legacy.PairingRefusal(_difference(label, _summary(name, recorded[name]),
                _summary(name, expected[name])))


def _difference(label, recorded, carried):
    start = f"This package's pairing record differs from the package in its {label}"
    if recorded == carried:
        # The two differ in a field no refusal prints, such as a name.
        return start + ". " + FRESH_PACKAGE
    return f"{start}: it records {recorded}, and the package carries {carried}. " + FRESH_PACKAGE


def _shown(value):
    """A version as a refusal may print it: only what has the form of one."""
    return value if type(value) is str and VERSION.fullmatch(value) else "an unreadable version"


def _version(value):
    return _shown(value.get("version") if type(value) is dict else None)


def _digest(value):
    if value is None:
        return "none"
    return value[:12] if type(value) is str and legacy.HEX.fullmatch(value) else "an unreadable digest"


def _summary(name, value):
    """What a refusal says of one member: versions and digest prefixes, never a name or a path."""
    if name == "trailing":
        if type(value) is not list or any(item not in MAY_TRAIL for item in value):
            return "an unreadable list"
        return " and ".join(item.replace("_", " ") for item in value) or "none"
    if name == "native_programs":
        if type(value) is not dict or any(type(item) is not dict for item in value.values()):
            return "an unreadable list"
        return ", ".join(sorted(_digest(item.get("sha256")) for item in value.values())) or "none"
    if type(value) is not dict:
        return "an unreadable entry"
    if name == "agent_team":
        return f"Meta {_version(value)}"
    other = (f"Core {_shown(value.get('core_version'))}" if name == "guide"
        else f"Toolkit {_version(value.get('toolkit'))}")
    return f"Meta {_version(value)}, {other}, gateway {_digest(value.get('gateway_sha256'))}"


def installed(distribution):
    """The version of a distribution installed in this Python environment, or None."""
    from importlib import metadata

    try:
        return metadata.version(distribution)
    except metadata.PackageNotFoundError:
        return None


def require_environment(recorded, find=None):
    """Refuse a Python environment whose SDKs are not the ones the record pairs.

    start.sh installs the package's guide client and its Toolkit into Forge's
    own environment. An environment kept from another package, or one whose
    preparation did not finish, can hold others. find answers the installed
    version of a distribution, or None.
    """
    find = installed if find is None else find
    guide = recorded.get("guide") if type(recorded) is dict else None
    application = recorded.get("application") if type(recorded) is dict else None
    toolkit = application.get("toolkit") if type(application) is dict else None
    forge = recorded.get("forge") if type(recorded) is dict else None
    wanted = (_version(guide), _version(toolkit))
    if "an unreadable version" in (*wanted, _shown(forge)):
        raise legacy.PairingRefusal("This package has no pairing record that Forge can read. " + FRESH_PACKAGE)
    for distribution, version, sentence in (
            (guide_sdk.DISTRIBUTION, wanted[0], f"This Forge {forge} runs its guide on Meta {wanted[0]}"),
            (TOOLKIT_DISTRIBUTION, wanted[1], f"This Forge {forge} carries Toolkit {wanted[1]} for its applications")):
        found = find(distribution)
        if found != version:
            shown = ("no " + distribution if found is None
                else f"{distribution} {found}" if type(found) is str and INSTALLED_VERSION.fullmatch(found)
                else f"{distribution} of an unreadable version")
            raise legacy.PairingRefusal(f"{sentence}; its Python environment has {shown}. " + PREPARE_AGAIN)


def main(argv=None):
    parser = argparse.ArgumentParser(description="Check a Forge package's pairing record against this Python environment.")
    parser.add_argument("--environment", type=Path, required=True,
        help="The package folder whose record the SDKs installed here must match")
    arguments = parser.parse_args(argv)
    try:
        data = json.loads(legacy._read(arguments.environment / legacy.MANIFEST), object_pairs_hook=legacy._unique_object)
        require_environment(data.get("pairing") if type(data) is dict else None)
    except legacy.PairingRefusal as refusal:
        parser.exit(1, f"{refusal}\n")
    except (legacy.DistributionError, OSError, ValueError):
        parser.exit(1, "Standalone preparation could not read this package's pairing record. Unpack a fresh bundle.\n")


if __name__ == "__main__":
    main()
