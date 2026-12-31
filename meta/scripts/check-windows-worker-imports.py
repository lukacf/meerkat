"""Exercise a staged Windows colony's imports without starting any work.

Run with a direct Windows x64 CPython 3.12 installation:
    python.exe -I -B -S check-windows-worker-imports.py ABSOLUTE_BUNDLE_ROOT

The launcher and the fresh worker must both work without site, .pth processing,
DLL search path adjustments or a checkout on the module search path.
"""

import ctypes
from ctypes import wintypes
import importlib
import json
import os
from pathlib import Path
import subprocess
import sys
import sysconfig
import tomllib


EXTENSIONS = (
    "_cffi_backend", "cryptography.hazmat.bindings._rust",
    "pydantic_core._pydantic_core", "rpds.rpds",
    "_win32sysloader", "win32api", "win32event", "win32job",
)


def check_runtime():
    executable = Path(sys.executable).resolve(strict=True)
    if (sys.platform != "win32" or sys.implementation.name != "cpython"
            or sys.version_info[:2] != (3, 12) or sysconfig.get_platform() != "win-amd64"
            or sys.prefix != sys.base_prefix
            or executable != (Path(sys.base_prefix) / "python.exe").resolve(strict=True)
            or not (sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode)):
        raise RuntimeError("Use direct Windows x64 CPython 3.12 with -I -B -S.")


def check_search_path(root):
    if sys.path[-2:] != [str(root), str(root / "python")]:
        raise RuntimeError("Expected the launcher root followed by its private Python libraries.")
    base = Path(sys.base_prefix).resolve()
    for entry in sys.path[:-2]:
        path = Path(entry).resolve()
        if not path.is_relative_to(base) or path.is_relative_to(base / "Lib" / "site-packages"):
            raise RuntimeError("Unexpected Python search path outside the isolated interpreter.")


def loaded_image(name):
    """Ask the loader where the already loaded image came from. Never load it here."""
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    handle = kernel.GetModuleHandleW
    handle.argtypes = [wintypes.LPCWSTR]
    handle.restype = wintypes.HMODULE
    filename = kernel.GetModuleFileNameW
    filename.argtypes = [wintypes.HMODULE, wintypes.LPWSTR, wintypes.DWORD]
    filename.restype = wintypes.DWORD
    module = handle(name)
    if not module:
        raise ctypes.WinError(ctypes.get_last_error())
    buffer = ctypes.create_unicode_buffer(32768)
    length = filename(module, buffer, len(buffer))
    if not 0 < length < len(buffer):
        raise ctypes.WinError(ctypes.get_last_error())
    return Path(buffer.value).resolve(strict=True)


def check_imports(root):
    check_runtime()
    check_search_path(root)
    # Keep the release launcher's prepare-only imports first. Preloading a
    # dependency here could hide a missing DLL in a fresh worker.
    from launchkit import rehearsal_worker, implementation_worker, deployment_worker
    from meerkat_meta import Meta
    import launch
    import launchkit
    from launchkit import guide_sdk, owned_worker
    from launchkit.cli.commands.host import child_environment

    dependencies = tomllib.loads((root / "pyproject.toml").read_text("utf-8"))["project"]["dependencies"]
    pins = [item.removeprefix("meerkat-meta==") for item in dependencies if item.startswith("meerkat-meta==")]
    if len(pins) != 1:
        raise RuntimeError("Expected one exact Meta SDK pin in the staged launcher.")
    version = pins[0]
    launch.release_version(root, {"version": version})
    if not callable(Meta.builder) or Meta.__module__ != "meerkat_meta.builder":
        raise RuntimeError("Missing bundled Meta builder.")

    python = root / "python"
    origins = {}

    def record(name, source, directory):
        path = Path(source).resolve(strict=True)
        if not path.is_relative_to(directory) or not path.is_file():
            raise RuntimeError(f"{name} resolved outside its staged directory: {path}")
        origins[name] = path.relative_to(root).as_posix()
        return path

    for module in (launch, launchkit, guide_sdk, owned_worker, rehearsal_worker, implementation_worker,
                   deployment_worker, sys.modules[child_environment.__module__]):
        name = module.__name__
        source = record(name, module.__file__, root)
        expected = root.joinpath(*name.split("."))
        expected = expected / "__init__.py" if module is launchkit else expected.with_suffix(".py")
        if source != expected:
            raise RuntimeError(f"Unexpected launcher module origin for {name}.")

    for name in ("meerkat_meta", "meerkat_meta.builder", "mcp.os.win32.utilities",
                 "pythoncom", "pywintypes", "win32com", "win32com.client.dynamic"):
        module = importlib.import_module(name)
        record(name, module.__file__, python)
    if not callable(sys.modules["win32com.client.dynamic"].Dispatch):
        raise RuntimeError("The Windows scheduler's Dispatch import is unavailable.")

    for name in EXTENSIONS:
        module = importlib.import_module(name)
        path = record(name, module.__file__, python)
        if path.suffix.lower() != ".pyd" or loaded_image(path.name) != path:
            raise RuntimeError(f"Expected the staged native extension for {name}.")
    # pywin32's Python shims alone cannot prove which COM binaries were loaded.
    for name in ("pythoncom312.dll", "pywintypes312.dll"):
        record(name, loaded_image(name), python)
    check_search_path(root)
    return {"sdk": version, "origins": origins}


def main(root):
    check_runtime()
    if not root.is_absolute():
        raise ValueError("Pass an absolute staged bundle directory.")
    root = root.resolve(strict=True)
    sys.path.extend([str(root), str(root / "python")])
    parent = check_imports(root)

    from launchkit import owned_worker
    from launchkit.cli.commands.host import child_environment

    owned_worker.select_worker_import_roots(root)
    # Execute this same check by filename. The real worker_command alone is
    # responsible for isolation flags and search paths in the new interpreter.
    entry = ("import json, runpy, sys; from pathlib import Path; "
             "probe = runpy.run_path(sys.argv[1]); "
             "print(json.dumps(probe['check_imports'](Path(sys.argv[2]))))")
    command = owned_worker.worker_command("-c", entry, str(Path(__file__).resolve()), str(root))
    child = subprocess.run(command, check=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                           env=child_environment(os.environ, inherit_provider=False), timeout=45)
    if json.loads(child.stdout) != parent:
        raise RuntimeError("The launcher and worker resolved different imports.")
    print(json.dumps({"launcher_and_worker": parent}, sort_keys=True))


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Expected an absolute staged bundle directory.")
    main(Path(sys.argv[1]))
