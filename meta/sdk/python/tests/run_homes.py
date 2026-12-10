"""The homes of a run of this suite.

A gateway writes under the home it is given: it keeps each session's comms
key pair under its state home (``XDG_STATE_HOME``, or else ``HOME``, on
Linux; ``HOME`` on macOS; ``LOCALAPPDATA`` on Windows). A row's gateway takes
the environment of this process, or of a process the row starts. Under the
caller's environment a run left key pairs under the caller's home, more at
every run.

``enter()`` gives this process homes of the run's own, in one temporary
directory, before a test module is imported: every process a row starts
takes them, whichever way the row starts it. ``leave()`` puts the caller's
values back and removes the directory. ``conftest.py`` calls both, and no
row has to do anything for it.

Two things under the caller's home are still read by a process a row starts.
Each is named to it by a variable of its own where the caller named none:
Python's user site (``PYTHONUSERBASE``), which a Python process of a row
imports from, and rustup's toolchains (``RUSTUP_HOME``), which the
repository's Cargo wrapper asks for the pinned toolchain's version.

The lookup of a built gateway (``gateway_lookup``) asks the Cargo wrappers
where they build, and their answer depends on the home. It asks them under
``as_started(os.environ)``: this process's environment with every home the
run set put back to the caller's. A home a row set itself is kept.
"""
from __future__ import annotations

import os
import shutil
import site
import tempfile
from collections.abc import Mapping
from pathlib import Path

# The variables a process finds a home by, on every platform.
HOMES = (
    "HOME",
    "USERPROFILE",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "LOCALAPPDATA",
    "APPDATA",
)

_root: Path | None = None
# Every variable the run set, with the value it set.
_set: dict[str, str] = {}
# What the caller had under each of those names; None where it had nothing.
_callers: dict[str, str | None] = {}


def _kept_under_the_callers_home() -> dict[str, str]:
    """The two places under the caller's home that a row's process still
    reads, by the variable that names each."""
    kept = {}
    user_base = site.getuserbase()
    if user_base:
        kept["PYTHONUSERBASE"] = user_base
    try:
        kept["RUSTUP_HOME"] = str(Path.home() / ".rustup")
    except RuntimeError:
        pass  # No home to find: rustup has none to read either.
    return kept


def enter() -> None:
    """Give this process homes of the run's own. A second call changes nothing."""
    global _root
    if _root is not None:
        return
    values = {name: value for name, value in _kept_under_the_callers_home().items() if name not in os.environ}
    root = Path(tempfile.mkdtemp(prefix="meta-sdk-run-homes-"))
    for name in HOMES:
        home = root / name.lower()
        home.mkdir()
        values[name] = str(home)
    for name, value in values.items():
        _callers[name] = os.environ.get(name)
        _set[name] = value
        os.environ[name] = value
    _root = root


def leave() -> None:
    """Put the caller's values back and remove the run's homes."""
    global _root
    if _root is None:
        return
    for name, value in _set.items():
        # A value that something set since is not this run's to undo.
        if os.environ.get(name) != value:
            continue
        if _callers[name] is None:
            del os.environ[name]
        else:
            os.environ[name] = _callers[name]
    shutil.rmtree(_root, ignore_errors=True)
    _set.clear()
    _callers.clear()
    _root = None


def root() -> Path | None:
    """The directory that holds the run's homes; nothing outside a run."""
    return _root


def as_started(environ: Mapping[str, str]) -> dict[str, str]:
    """``environ`` with every home the run set put back to what the caller
    had under that name. A home whose value is no longer the run's, because
    a row set it, keeps the row's value. The two variables that name a place
    under the caller's home stay: they say what the caller's home says."""
    started = dict(environ)
    for name in HOMES:
        if name not in _set or started.get(name) != _set[name]:
            continue
        if _callers[name] is None:
            del started[name]
        else:
            started[name] = _callers[name]
    return started


def key_pair_roots(environ: Mapping[str, str]) -> list[Path]:
    """Where a gateway that is given ``environ`` keeps its sessions' comms
    key pairs: every platform's place under the homes ``environ`` names."""
    places = []
    if environ.get("XDG_STATE_HOME"):
        places.append(Path(environ["XDG_STATE_HOME"]) / "meerkat")
    if environ.get("HOME"):
        places.append(Path(environ["HOME"]) / ".local" / "state" / "meerkat")
        places.append(Path(environ["HOME"]) / "Library" / "Application Support" / "meerkat")
    if environ.get("LOCALAPPDATA"):
        places.append(Path(environ["LOCALAPPDATA"]) / "meerkat")
    return [place / "session_comms_identity" for place in places]
