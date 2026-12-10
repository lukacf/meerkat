"""Where the rows of this suite that look for a built ``rpc_gateway`` find it.

Two Cargo wrappers build this tree, and each keeps a target root of its own:

- Meta's wrapper, ``meta/scripts/repo-cargo`` (what ``make -C meta`` runs);
- the repository's wrapper, ``scripts/repo-cargo`` at the checkout's root
  (what ``./scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway`` runs
  there, and what CI builds with).

``META_GATEWAY_BIN`` names a gateway outright and wins: nothing else is looked
at, also when the path it names is wrong. Without it the lookup asks each
wrapper for its target root (``--print-env``) and takes the first
``debug/rpc_gateway`` that can be run, Meta's lane before the repository's. A
file there that cannot be run is no gateway: the lookup goes on to the other
lane. A tree with a gateway in each lane runs Meta's, whichever is newer; a
line in the run's summary names the gateway that was found.

The repository's wrapper is asked only when Meta's lane holds no gateway. Its
``--print-env`` creates its lane directory and a directory of toolchain shims;
Meta's creates nothing. With ``CARGO_TARGET_DIR`` set both wrappers build into
that one root: it is looked at once, and a gateway found there is said to be
under it, not built with either wrapper.

A lookup that finds nothing says every path it looked at and the command that
builds a gateway, so that a skipped row says why it was skipped.

A run of this suite gives its process homes of its own (``run_homes``), and a
wrapper asked under those would name a root in an empty home. A lookup that
is given no environment reads this process's with the run's homes put back
to the caller's (``run_homes.as_started``); a home a row set itself is kept.

Not every real-gateway file of the suite calls this lookup: some take a
gateway from the variable alone, or from the variable and one fixed path, and
skip their rows without it, each with a reason of its own. The lookup and the
summary's line speak for the files that call it.
"""
from __future__ import annotations

import os
import subprocess
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path

from . import run_homes

VARIABLE = "META_GATEWAY_BIN"
BUILD_COMMAND = "./scripts/repo-cargo build -p meerkat-meta --bin rpc_gateway"
# Both wrappers build into this root when the caller sets it, so a gateway
# found under it says nothing about which of them built it.
SHARED_ROOT = "CARGO_TARGET_DIR"

_META = Path(__file__).resolve().parents[3]
# (whose lane a row says it is, the wrapper, the directory it is run in)
_WRAPPERS = (
    ("Meta's wrapper", _META / "scripts" / "repo-cargo", _META),
    ("the repository's wrapper", _META.parent / "scripts" / "repo-cargo", _META.parent),
)


def _can_be_run(path: str) -> bool:
    return os.path.isfile(path) and os.access(path, os.X_OK)


@dataclass(frozen=True)
class GatewayLookup:
    """What one lookup resolved, and what it looked at."""

    path: str
    """The gateway to run. With the variable set it is the path the variable
    names, whether or not a file is there; otherwise the built gateway, a
    file that can be run, or nothing where no lane holds one."""
    source: str
    """Where ``path`` comes from: the variable's name, the wrapper whose lane
    holds it, or ``CARGO_TARGET_DIR`` when the caller set that root for both
    wrappers. Empty when nothing was found."""
    looked_at: tuple[tuple[str, str], ...]
    """Every place the lookup examined, in order: (whose, path)."""
    unread: tuple[str, ...]
    """The wrappers whose environment could not be read."""

    @property
    def found(self) -> bool:
        # A built gateway is only ever a file that can be run. A named one is
        # found when it is a file: each caller decides what a named file that
        # cannot be run means, and none of them looks for another.
        return bool(self.path) and os.path.isfile(self.path)

    def missing_reason(self) -> str:
        """Why a row has no gateway to run against: what was looked at, and
        the command that builds one."""
        if self.source == VARIABLE:
            return f"{VARIABLE} names no rpc_gateway file: {self.path or '(an empty value)'}"
        parts = [f"no built rpc_gateway: {VARIABLE} is not set"]
        if self.looked_at:
            places = " or ".join(f"{path} ({whose})" for whose, path in self.looked_at)
            parts.append(f"and there is no executable file at {places}")
        for whose in self.unread:
            parts.append(f"and the build root of {whose} could not be read (repo-cargo --print-env)")
        return ", ".join(parts) + f". Build one from the repository's root with: {BUILD_COMMAND}"

    def report_line(self) -> str:
        """One line for the summary of a run, where it stands before pytest's
        own totals: the gateway found for the rows that look for one, or
        where the lookup looked."""
        if self.found:
            if self.source == VARIABLE:
                how = f"named by {VARIABLE}"
            elif self.source == SHARED_ROOT:
                how = f"under {SHARED_ROOT}"
            else:
                how = f"built with {self.source}"
            return f"rpc_gateway for the rows that look for one: {self.path} ({how})"
        return f"rpc_gateway for the rows that look for one: none. {self.missing_reason()}"


# A wrapper's answer depends on its environment alone, and several files ask
# in one run: each wrapper is run once per environment. The key holds a hash
# of the environment, not its values.
_roots: dict[tuple[str, int], str] = {}


def _target_root(wrapper: Path, directory: Path, environ: Mapping[str, str]) -> str:
    key = (str(wrapper), hash(tuple(sorted(environ.items()))))
    if key in _roots:
        return _roots[key]
    try:
        printed = subprocess.run(
            [str(wrapper), "--print-env"], cwd=directory, env=dict(environ),
            check=True, capture_output=True, text=True, timeout=120,
        ).stdout
    except (OSError, subprocess.SubprocessError):
        return ""
    for line in printed.splitlines():
        if line.startswith("CARGO_TARGET_DIR="):
            root = line.split("=", 1)[1].strip()
            if root:
                _roots[key] = root
            return root
    return ""


def _read(environ: Mapping[str, str] | None) -> Mapping[str, str]:
    """The environment a lookup reads: the one it is given, or else this
    process's with the run's homes put back to the caller's."""
    return run_homes.as_started(os.environ) if environ is None else environ


def find_built_gateway(environ: Mapping[str, str] | None = None) -> GatewayLookup:
    """The gateway this tree built, Meta's lane before the repository's: the
    first ``debug/rpc_gateway`` that can be run. A file there that cannot be
    run is no gateway and does not end the search. The variable is not read."""
    environ = _read(environ)
    # A root the caller set is one place, whichever wrapper names it first.
    shared = bool(environ.get(SHARED_ROOT))
    looked_at: list[tuple[str, str]] = []
    unread: list[str] = []
    for whose, wrapper, directory in _WRAPPERS:
        root = _target_root(wrapper, directory, environ)
        if not root:
            unread.append(whose)
            continue
        place = SHARED_ROOT if shared else whose
        candidate = str(Path(root) / "debug" / "rpc_gateway")
        if all(candidate != path for _, path in looked_at):
            looked_at.append((place, candidate))
        if _can_be_run(candidate):
            return GatewayLookup(candidate, place, tuple(looked_at), tuple(unread))
        if shared:
            break
    return GatewayLookup("", "", tuple(looked_at), tuple(unread))


def find_gateway(environ: Mapping[str, str] | None = None) -> GatewayLookup:
    """The gateway the variable names, or else the one this tree built."""
    environ = _read(environ)
    named = environ.get(VARIABLE)
    if named is not None:
        # Never discover a different binary for an explicitly invalid path.
        # An absolute path also keeps Popen from searching PATH for a bare name.
        path = os.path.realpath(named) if named.strip() else ""
        return GatewayLookup(path, VARIABLE, ((VARIABLE, path),) if path else (), ())
    return find_built_gateway(environ)


def find_gateway_as_written(environ: Mapping[str, str] | None = None) -> GatewayLookup:
    """For the files that take a named path as it is written and read an
    empty variable as unset: that path, or else the gateway this tree built."""
    environ = _read(environ)
    named = environ.get(VARIABLE, "").strip()
    if named:
        return GatewayLookup(named, VARIABLE, ((VARIABLE, named),), ())
    return find_built_gateway(environ)


_reported: list[GatewayLookup] = []


def report(lookup: GatewayLookup) -> GatewayLookup:
    """Have the run's summary say which gateway ``lookup`` resolved."""
    if lookup not in _reported:
        _reported.append(lookup)
    return lookup


def reported() -> tuple[GatewayLookup, ...]:
    return tuple(_reported)
