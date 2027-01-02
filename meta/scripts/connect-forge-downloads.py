"""Build and unpack-test the native Connect and Forge companion download."""

import argparse
import gzip
import hashlib
from importlib import metadata
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[2]
FORGE = ROOT / "meta/installer"
SDK = ROOT / "meta/sdk/python"
LAUNCHER = FORGE / "release/colony"
sys.path.insert(0, str(FORGE))
from launchkit import guide_sdk, source_colony
from launchkit.cli.commands.host import child_environment


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True)


def revision():
    if git("status", "--porcelain", "--untracked-files=normal"):
        raise ValueError("Build in a clean Git checkout.")
    return git("rev-parse", "--verify", "HEAD").strip()


def version():
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    sdk = tomllib.loads((SDK / "pyproject.toml").read_text(encoding="utf-8"))["project"]["version"]
    forge = tomllib.loads((FORGE / "pyproject.toml").read_text(encoding="utf-8"))["project"]
    manifest = ROOT / "connect/crates/meerkat-connect/Cargo.toml"
    connect = tomllib.loads(manifest.read_text(encoding="utf-8"))["package"]["version"]
    if (workspace != guide_sdk.declared_core_version() or sdk != workspace
            or connect != workspace or forge["version"] != workspace
            or f"meerkat-meta=={sdk}" not in forge["dependencies"]):
        raise ValueError("Core, Connect, Forge, the Guide and the Meta Python SDK must share one version.")
    return workspace


def target():
    if sys.version_info[:2] != (3, 12) or sys.implementation.name != "cpython":
        raise ValueError("Build with CPython 3.12.")
    machine = platform.machine()
    name = {
        ("linux", "x86_64"): "linux-x86_64",
        ("linux", "aarch64"): "linux-arm64",
        ("darwin", "arm64"): "macos-arm64",
        ("darwin", "x86_64"): "macos-x86_64",
    }.get((sys.platform, machine))
    if not name:
        raise ValueError(f"Unsupported colony build platform: {sys.platform} {machine}")
    return name


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def copy(source, dest, *, executable=False):
    if source.is_symlink() or not source.is_file() or dest.exists():
        raise ValueError(f"Unexpected build input or duplicate destination: {source.name}")
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, dest)
    dest.chmod(0o700 if executable else 0o600)


def tracked(folder, dest, *names):
    paths = git("ls-files", "-z", "--", *((folder / name).relative_to(ROOT).as_posix() for name in names))
    for name in paths.split("\0"):
        if name:
            file = ROOT / name
            copy(file, dest / file.relative_to(folder))


def dependencies(work, bundle, release):
    """Build the SDK from this commit and install the exact binary dependencies next to it."""
    source = work / "sdk"
    tracked(SDK, source, "pyproject.toml", "meerkat_meta")
    frozen = FORGE / "requirements-standalone.txt"
    expected = {}
    for line in frozen.read_text().splitlines():
        spec = line.partition("#")[0].strip()
        if not spec:
            continue
        if not re.fullmatch(r"[a-z0-9-]+==[a-zA-Z0-9.]+", spec):
            raise ValueError("Every standalone Python dependency must have an exact version.")
        name, value = spec.split("==")
        expected[name] = value
    expected["meerkat-meta"] = release
    env = child_environment(os.environ, inherit_provider=False)
    subprocess.run([sys.executable, "-I", "-m", "venv", work / "venv"], check=True, env=env)
    pip = [work / "venv/bin/python", "-I", "-m", "pip", "--disable-pip-version-check"]
    wheels = work / "wheels"
    subprocess.run([*pip, "wheel", "--no-deps", "--wheel-dir", wheels, source], check=True, env=env)
    subprocess.run([*pip, "download", "--only-binary=:all:", "-r", frozen, "-d", wheels],
                   check=True, env=env)
    libs = bundle / "python"
    subprocess.run([*pip, "install", "--no-index", "--no-compile", "--only-binary=:all:",
                    "--find-links", wheels, "--target", libs, "-r", frozen, f"meerkat-meta=={release}"],
                   check=True, env=env)
    # Console entry points refer to the temporary build interpreter. Only
    # libraries and their package metadata belong in the private import tree.
    if (libs / "bin").exists():
        shutil.rmtree(libs / "bin")
    installed = {re.sub(r"[-_.]+", "-", d.name.lower()): d.version
                 for d in metadata.distributions(path=[str(libs)])}
    if installed != expected:
        raise ValueError("Unexpected Python dependency closure.")


def check_browser_commands(bundle, *, windows=False):
    # "open" exists even when the host lacks the hidden commands used by
    # ColonyClient. Ask the staged programs before assembling the rest of the
    # download. The installed deployment and recovery smoke still runs later.
    checks = (
        ("meerkat-colony", ("browser-models", "browser-plan", "browser-host", "browser-control")),
        ("meerkat-connect", ("agent",)),
    )
    env = child_environment(os.environ, inherit_provider=False)
    connect = bundle / "bin" / ("meerkat-connect.exe" if windows else "meerkat-connect")
    expected = f"meerkat-connect {version()}".encode("ascii")
    try:
        result = subprocess.run([connect, "--version"], cwd=bundle, env=env, stdin=subprocess.DEVNULL,
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=30, check=True)
    except (OSError, subprocess.SubprocessError):
        raise ValueError("Cannot read the staged meerkat-connect version.") from None
    if result.stdout.splitlines() != [expected]:
        raise ValueError("The staged meerkat-connect version differs from the selected release.")
    for name, commands in checks:
        executable = bundle / "bin" / (name + ".exe" if windows else name)
        for command in commands:
            try:
                subprocess.run([executable, command, "--help"], cwd=bundle, env=env,
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                               timeout=30, check=True)
            except (OSError, subprocess.SubprocessError):
                raise ValueError(f"Cannot run the staged {name} {command} --help.") from None


def stage(work, bundle, binaries, identity):
    if set(binaries) != set(source_colony.TARGETS):
        raise ValueError("Missing or extra native tools.")
    for name, path in binaries.items():
        tool = bundle / "bin" / name
        copy(path, tool, executable=True)
        if identity["target"] in ("macos-arm64", "macos-x86_64"):
            # Match rkat on both Mac architectures. Sign the staged copy
            # before probing and hashing it. Smoke verifies the extracted bytes.
            subprocess.run(["/usr/bin/codesign", "--force", "--sign", "-", tool],
                           check=True, timeout=60)
    check_browser_commands(bundle)
    tracked(FORGE, bundle, "launchkit", "pyproject.toml")
    copy(LAUNCHER / "launch.py", bundle / "launch.py")
    copy(LAUNCHER / "meta-forge", bundle / "meta-forge", executable=True)
    stage_assets(bundle)
    dependencies(work, bundle, identity["version"])
    write_manifest(bundle, identity, {"meta-forge", *(f"bin/{name}" for name in binaries)})


def stage_assets(bundle):
    tracked(FORGE, bundle, "assets", "web/freeform-animation.mjs",
            "LICENSE-APACHE", "LICENSE-MIT", "THIRD_PARTY_NOTICES.md", "requirements-standalone.txt")
    copy(LAUNCHER / "README.md", bundle / "README.md")
    # Only ship the entry points overwritten by web/build.mjs and its
    # freshly recreated font folder. Ignore stale output in reused checkouts.
    dist = FORGE / "web/dist"
    assets = [dist / name for name in ("index.html", "app.js", "app.css", "assets/meerkat-transparent.png")]
    for asset in [*assets, *sorted((dist / "fonts").glob("*.woff2"))]:
        copy(asset, bundle / asset.relative_to(FORGE))


def write_manifest(bundle, identity, executables):
    files = {}
    for path in sorted(bundle.rglob("*")):
        if path.is_symlink() or (os.name == "nt" and path.is_junction()) or not (path.is_dir() or path.is_file()):
            raise ValueError("Unexpected file in download.")
        if path.is_file():
            name = path.relative_to(bundle).as_posix()
            if os.name != "nt":
                path.chmod(0o700 if name in executables else 0o600)
            if path.suffix in {".pyc", ".pth"} or path.name == "direct_url.json":
                raise ValueError(f"Unexpected Python build metadata: {name}")
            files[name] = {"sha256": sha256(path), "size": path.stat().st_size}
    with (bundle / "manifest.json").open("x", encoding="utf-8", newline="\n") as stream:
        stream.write(json.dumps({**identity, "files": files}, indent=2) + "\n")
    return files


def pack(bundle, output):
    def normalize(member):
        if not (member.isdir() or member.isfile()):
            raise ValueError("Archive members must be plain files or directories.")
        member.uid = member.gid = member.mtime = 0
        member.uname = member.gname = ""
        member.mode = 0o700 if member.isdir() or member.mode & 0o100 else 0o600
        return member

    with output.open("xb") as stream:
        with gzip.GzipFile(filename="", fileobj=stream, mode="wb", mtime=0, compresslevel=3) as gz:
            with tarfile.open(mode="w|", fileobj=gz) as archive:
                archive.add(bundle, arcname=bundle.name, filter=normalize)


def smoke(archive, directory, prefix):
    with tarfile.open(archive) as packed:
        packed.extractall(directory, filter="data")
    # Launch from outside the extracted bundle, with no Python site packages,
    # provider configuration, checkout paths or writable state inside it.
    home = directory / "home"
    home.mkdir(mode=0o700)
    bundle = directory / prefix
    env = {"PYTHON_BIN": sys.executable, "HOME": str(home), "PATH": "/usr/bin:/bin"}
    # An emulator can run the wrong build. Check each extracted tool before
    # launching the installer. Retain signature verification on macOS.
    selected = target()
    for name in source_colony.TARGETS:
        tool = bundle / "bin" / name
        if sys.platform == "darwin":
            subprocess.run(["/usr/bin/lipo", tool, "-verify_arch", selected.removeprefix("macos-")],
                           env=env, check=True, timeout=60)
            # Ad hoc signatures are valid here. Browser Gatekeeper checks are separate.
            subprocess.run(["/usr/bin/codesign", "--verify", "--verbose=2", tool],
                           env=env, check=True, timeout=60)
        else:
            # ELF64 little-endian, then e_machine (EM_X86_64 or EM_AARCH64).
            expected = {"linux-x86_64": 62, "linux-arm64": 183}[selected]
            with tool.open("rb") as stream:
                header = stream.read(64)
            if (len(header) != 64 or header[:7] != b"\x7fELF\x02\x01\x01"
                    or int.from_bytes(header[18:20], "little") != expected):
                raise ValueError(f"{name} does not match the selected Linux target {selected}.")
    # Installing includes the full prepare-only check. Confirm the ordinary
    # entry point exists in the disposable home before exercising the host.
    subprocess.run([bundle / "meta-forge", "serve", "--colony", "--install-shortcut"],
                   cwd=directory, env=env, check=True, timeout=180)
    shortcut = home / ("Applications/Meerkat Forge.app/Contents/MacOS/forge"
                       if sys.platform == "darwin" else ".local/share/applications/ai.rkat.Forge.desktop")
    if shortcut.is_symlink() or not shortcut.is_file() or not os.access(shortcut, os.X_OK):
        raise ValueError("The packaged launcher did not install an executable Forge shortcut.")
    subprocess.run([sys.executable, "-I", "-S", "-B", FORGE / "tests/test_colony_native.py", bundle],
                   cwd=directory, env=env, check=True, timeout=240)


def build(output):
    commit = revision()
    identity = {"schema": 1, "commit": commit, "version": version(), "target": target()}
    prefix = f"meerkat-connect-forge-{identity['version']}-{identity['target']}"
    if output.exists() and any(output.iterdir()):
        raise ValueError("Use a new downloads directory.")
    os.environ.update(CARGO_PROFILE_RELEASE_META_STRIP="symbols", CARGO_INCREMENTAL="0")
    remaps = [(ROOT, "/src/meerkat"), (Path.home(), "/build")]
    if os.environ.get("CARGO_TARGET_DIR"):
        remaps.append((Path(os.environ["CARGO_TARGET_DIR"]), "/target"))
    os.environ["RUSTFLAGS"] = " ".join(f"--remap-path-prefix={p}={dest}" for p, dest in remaps)
    web = FORGE / "web"
    subprocess.run(["npm", "ci", "--silent"], cwd=web, check=True,
                   env=child_environment(os.environ, inherit_provider=False))
    binaries = source_colony.build(release=True)
    with tempfile.TemporaryDirectory(prefix="colony-download-") as temp:
        work = Path(temp).resolve()
        bundle = work / prefix
        stage(work, bundle, binaries, identity)
        if revision() != commit:
            raise ValueError("The checkout changed during the build.")
        archive = work / (prefix + ".tar.gz")
        pack(bundle, archive)
        digest = sha256(archive)
        smoke(archive, work / "check", prefix)
        finish(archive, output, identity, digest)


def finish(archive, output, identity, digest):
    """Publish only the three checked local files. The Ubuntu signer compares LF bytes."""
    prefix = f"meerkat-connect-forge-{identity['version']}-{identity['target']}"
    if archive.name != prefix + ".tar.gz" or archive.is_symlink() or sha256(archive) != digest:
        raise ValueError("Archive changed during verification.")
    if output.exists() and any(output.iterdir()):
        raise ValueError("Use a new downloads directory.")
    index = archive.with_name(prefix + "-index.json")
    index.write_bytes((json.dumps({**identity, "archive": archive.name, "sha256": digest,
                                  "size": archive.stat().st_size, "python": "3.12"}, indent=2) + "\n").encode())
    checksums = archive.with_name(archive.name + ".sha256")
    checksums.write_bytes(f"{digest}  {archive.name}\n{sha256(index)}  {index.name}\n".encode("ascii"))
    output.mkdir(parents=True, exist_ok=True)
    for item in (archive, index, checksums):
        shutil.move(item, output / item.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["build"])
    parser.add_argument("--output", required=True, type=Path)
    opts = parser.parse_args()
    os.umask(0o077)
    build(opts.output.resolve())
