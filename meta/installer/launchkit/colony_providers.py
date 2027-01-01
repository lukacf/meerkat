"""Private destination keys for the providers named by one reviewed portable team."""
from __future__ import annotations

from contextlib import contextmanager, ExitStack
import hashlib
import os
from pathlib import Path
import re
import tomllib

from . import provider_settings
from .local_team import SelectedTeam
from .meta_host_startup import _json
from .planner import ENV_KEYS
from .provider_settings import ProviderSettings, _FILENAME


@contextmanager
def _lock_directory(directory: int | Path):
    windows = provider_settings._windows
    if windows is not None:
        # A stable file keeps the same lock across settings replacement and
        # removal. The caller holds the private directory against redirection.
        with windows._pinned_file(directory / "provider.lock", create=True, exclusive=True) as lock:
            windows._identity(lock, directory=False, private=True)
            yield
        return
    try:
        import fcntl
    except ImportError:
        raise ValueError("Saved provider changes require private directory locking.") from None
    fcntl.flock(directory, fcntl.LOCK_EX | fcntl.LOCK_NB)
    yield  # The enclosing directory context closes the descriptor.


def _remove(directory: int | Path):
    if provider_settings._windows is not None:
        (directory / _FILENAME).unlink()
        return
    os.unlink(_FILENAME, dir_fd=directory)
    os.fsync(directory)


def _record(directory: int | Path, digest: str, provider: str) -> dict | None:
    keys, snapshot = ProviderSettings._read(directory)
    if snapshot is None:
        return None
    if set(keys) != {provider}:
        raise ValueError
    # A replacement is a new file even when saved under the same team.
    # Derive a review revision from metadata only, never from key bytes.
    _, identity = snapshot
    device, inode, *_, modified = identity
    revision = hashlib.sha256(f"{digest}:{provider}:{device}:{inode}:{modified}".encode()).hexdigest()
    return {"sha256": digest, "provider": provider, "revision": revision}


def list_saved(root: Path) -> list[dict]:
    """Include earlier designs and keys saved before a first deployment."""
    rows = []
    with ExitStack() as held:
        try:
            if provider_settings._windows is not None:
                held.enter_context(provider_settings._windows.hold_private_directory(root, create=False))
            paths = sorted(root.iterdir())
        except FileNotFoundError:
            return rows
        for path in paths:
            match = re.fullmatch(r"colony-([0-9a-f]{64})-([a-z]+)", path.name)
            if not match or match[2] not in ENV_KEYS:
                continue
            with ProviderSettings(path, environ={})._directory() as directory:
                row = _record(directory, match[1], match[2])
                if row:
                    rows.append(row)
    return rows


def removal_selection(request, body: bytes) -> dict | None:
    if request.scope.get("query_string"):
        raise ValueError
    if request.method == "GET":
        if request.headers.getlist("content-length") not in ([], ["0"]) or "transfer-encoding" in request.headers:
            raise ValueError
        return None
    types = request.headers.getlist("content-type")
    if (request.method != "POST" or len(body) > 1024 or len(types) != 1
            or types[0].split(";")[0].strip().lower() != "application/json"):
        raise ValueError
    data = _json(body)
    if (not isinstance(data, dict) or set(data) != {"sha256", "provider", "revision", "remove"}
            or data["remove"] is not True or data["provider"] not in ENV_KEYS
            or not all(re.fullmatch("[0-9a-f]{64}", data[key]) for key in ("sha256", "revision"))):
        raise ValueError
    del data["remove"]
    return data


def remove_saved(root: Path, *, sha256: str, provider: str, revision: str):
    if not re.fullmatch("[0-9a-f]{64}", sha256) or provider not in ENV_KEYS:
        raise ValueError
    settings = ProviderSettings(root / f"colony-{sha256}-{provider}", environ={})
    with settings._directory() as directory, _lock_directory(directory):
        row = _record(directory, sha256, provider)
        if not row or row["revision"] != revision:
            raise ValueError
        _remove(directory)


class ColonyProviders:
    def __init__(self, root: Path, team: SelectedTeam, environ: dict[str, str]):
        if hashlib.sha256(team.content).hexdigest() != team.digest:
            raise ValueError
        try:
            definition = tomllib.loads(_json(team.content)["definition_toml"])
            required = {profile["provider"] for profile in definition["profiles"].values()}
        except (KeyError, TypeError, AttributeError):
            raise ValueError from None
        if not required or not required.issubset(ENV_KEYS):
            raise ValueError
        self._env = environ
        # A single provider per private directory permits atomic removal without
        # rewriting another provider's file. Never reuse Forge's Guide settings.
        self._roots = {name: root / f"colony-{team.digest}-{name}" for name in sorted(required)}

    def selection(self) -> tuple[dict, dict[str, str]]:
        env = dict(self._env)
        rows = []
        for provider, root in self._roots.items():
            settings = ProviderSettings(root, environ=dict(self._env))
            status = settings.restore()
            if status["load_error"]:
                raise ValueError
            row = next(item for item in status["providers"] if item["provider"] == provider)
            if row["source"] == "saved":
                key = ENV_KEYS[provider]
                env[key] = settings.environ[key]
            rows.append(row)
        return {"host_configured": False, "providers": rows}, env

    def change(self, provider: str, *, api_key: str | None = None, remove: bool = False) -> dict:
        if provider not in self._roots or (not remove and not isinstance(api_key, str)):
            raise ValueError
        settings = ProviderSettings(self._roots[provider], environ=dict(self._env))
        if provider in settings.inherited:
            raise ValueError
        with settings._directory(create=True) as directory, _lock_directory(directory):
            keys, _ = settings._read(directory)
            if set(keys) - {provider}:
                raise ValueError
            if remove:
                if provider in keys:
                    _remove(directory)
            else:
                settings.save(provider, api_key)
        return self.selection()[0]
