"""Rehearse the Python part of the Forge download on a clean Windows checkout.

No desktop, services, release assets or native Meerkat binaries are involved.
The producer's supported download platforms remain unchanged.
"""
import ctypes
from importlib import metadata, util
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import sysconfig
import tempfile


HERE = Path(__file__).resolve().parent
INDEX = "https://pypi.org/simple"


def load(name):
    spec = util.spec_from_file_location(name, HERE / f"{name}.py")
    module = util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def check_host():
    if (sys.platform != "win32" or sys.implementation.name != "cpython"
            or sys.version_info[:2] != (3, 12) or sysconfig.get_platform() != "win-amd64"
            or ctypes.sizeof(ctypes.c_void_p) != 8 or sys.prefix != sys.base_prefix
            or not (sys.flags.isolated and sys.flags.no_site and sys.flags.dont_write_bytecode)):
        raise SystemExit("Run with direct Windows x64 CPython 3.12 -I -B -S.")
    python = Path(sys.executable).resolve(strict=True)
    if python != Path(sys.base_prefix).resolve(strict=True) / "python.exe":
        raise SystemExit("Select the base Python executable.")
    print(f"Interpreter: {python} ({sys.version}, {sysconfig.get_platform()})", flush=True)
    for dll in ("python312.dll", "python3.dll"):
        ctypes.WinDLL(str(python.with_name(dll).resolve(strict=True)))
    for dll in ("vcruntime140.dll", "vcruntime140_1.dll"):
        ctypes.WinDLL(dll)


def pinned_requirements(path, windows):
    pins = {"pywin32": windows.PYWIN32_VERSION}
    for line in path.read_text(encoding="utf-8").splitlines():
        spec = line.partition("#")[0].strip()
        if not spec:
            continue
        match = re.fullmatch(r"([a-z0-9-]+)==([0-9][a-zA-Z0-9.]+)", spec)
        if not match or match[1] in pins or match[1] == "meerkat-meta":
            raise ValueError(f"Expected a unique standalone dependency pin, got {spec!r}")
        pins[match[1]] = match[2]
    return pins


def check_inventory(libs, expected):
    found = sorted((re.sub(r"[-_.]+", "-", dist.name.lower()), dist.version)
                   for dist in metadata.distributions(path=[str(libs)]))
    if found != sorted(expected.items()):
        raise ValueError(f"Unexpected staged dependencies: {found}")
    for path in libs.rglob("*"):
        if (path.is_symlink() or path.suffix.lower() in {".pth", ".pyc", ".exe"}
                or path.name == "direct_url.json"):
            raise ValueError(f"Unexpected runtime file: {path.relative_to(libs)}")
    print(f"Verified {len(found)} staged distributions", flush=True)


def stage(producer, windows, work, bundle, env):
    release = producer.version()
    source = work / "sdk"
    producer.tracked(producer.SDK, source, "pyproject.toml", "meerkat_meta")
    producer.tracked(producer.FORGE, bundle, "launchkit", "pyproject.toml")
    producer.tracked(producer.LAUNCHER, bundle, "launch.py")
    pins = pinned_requirements(producer.FORGE / "requirements-standalone.txt", windows)
    specs = [f"{name}=={version}" for name, version in pins.items()]
    wheels = work / "wheels"
    libs = bundle / "python"

    # Only pip uses this venv. Run the import check in a fresh base interpreter.
    subprocess.run([sys.executable, "-I", "-m", "venv", work / "venv"], env=env, check=True)
    pip = [work / "venv/Scripts/python.exe", "-I", "-m", "pip",
           "--disable-pip-version-check", "--no-cache-dir", "--no-input"]
    public = ["--index-url", INDEX, "--only-binary=:all:"]
    subprocess.run([*pip, "wheel", "--no-deps", *public, "--wheel-dir", wheels, source],
                   env=env, check=True)
    sdk = wheels / f"meerkat_meta-{release}-py3-none-any.whl"
    producer.guide_sdk.verify(sdk.read_bytes())
    print(f"Checkout SDK: {sdk.name} sha256={producer.sha256(sdk)}", flush=True)
    subprocess.run([*pip, "download", *public, "--dest", wheels, *specs], env=env, check=True)
    windows.check_windows_wheel(wheels)
    # Install by name from the fresh wheelhouse so no temporary source path
    # is recorded in the bundle. No index may supply the SDK.
    subprocess.run([*pip, "install", "--no-index", "--find-links", wheels, "--only-binary=:all:",
                    "--no-compile", "--target", libs, *specs, f"meerkat-meta=={release}"],
                   env=env, check=True)
    for name in ("Scripts", "bin"):
        if (libs / name).exists():
            shutil.rmtree(libs / name)
    windows.stage_windows_runtime(libs, wheels)
    check_inventory(libs, {**pins, "meerkat-meta": release})


def main():
    check_host()
    producer = load("connect-forge-downloads")
    windows = load("colony_windows_dependencies")
    print(f"Source commit: {producer.revision()}", flush=True)
    with tempfile.TemporaryDirectory(prefix="fw-", dir=os.environ.get("RUNNER_TEMP")) as folder:
        work = Path(folder).resolve()
        if work.is_relative_to(producer.ROOT):
            raise ValueError("Choose a temporary directory outside the checkout.")
        bundle = work / "app"
        env = producer.child_environment(os.environ, inherit_provider=False)
        env = {k: v for k, v in env.items() if not k.startswith(("PIP_", "PYTHON"))}
        env.update(PIP_CONFIG_FILE=os.devnull, TEMP=str(work), TMP=str(work))
        stage(producer, windows, work, bundle, env)
        subprocess.run([sys.executable, "-I", "-B", "-S", HERE / "check-windows-worker-imports.py", bundle],
                       cwd=work, env=env, check=True, timeout=120)


if __name__ == "__main__":
    main()
