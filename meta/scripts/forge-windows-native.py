"""Build a Windows Forge candidate or check independently pinned native tools.

Use base x64 Windows CPython 3.12 -I -B -S and Git for Windows Bash for
builds. Inspect can also check the bytes offline on Linux. A build report
is a measurement only. Stage requires separately supplied digests and a
fresh private scratch directory. Discard scratch after any failed check.
Package builds from source in this invocation. Its observed hashes check
continuity through extraction and confer no release or upload authority.
"""
import argparse
from contextlib import redirect_stdout
from importlib import util
import json
import os
import platform
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile

spec = util.spec_from_file_location("windows_imports", Path(__file__).with_name("forge-windows-imports.py"))
imports = util.module_from_spec(spec)
spec.loader.exec_module(imports)
producer = imports.load("connect-forge-downloads")
tools = imports.load("colony_windows_tools")
source = producer.source_colony
TRIPLE = "x86_64-pc-windows-msvc"


def check_bash(bash):
    if not bash.is_absolute() or bash.name.lower() != "bash.exe" or not bash.is_file():
        raise ValueError("Pass the absolute path of Git for Windows bash.exe.")


def build(bash, sha):
    check_bash(bash)
    if producer.revision() != sha:
        raise ValueError("Select the clean checkout's full commit.")
    version = producer.version()
    wrapper, *args = source.native_build_command(release=True)
    env = producer.child_environment(os.environ, inherit_provider=False)
    env.update(CARGO_PROFILE_RELEASE_META_STRIP="symbols", CARGO_INCREMENTAL="0")
    # Bash runs the repository wrapper directly, without interpolating paths
    # or arguments into a shell command. Cargo writes its native JSON paths.
    command = [bash, "--noprofile", "--norc", wrapper.relative_to(producer.ROOT).as_posix(),
               *args, "--target", TRIPLE]
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as output:
        subprocess.run(command, cwd=producer.ROOT, env=env, check=True, stdout=output)
        output.seek(0)
        paths = source.artifacts(output, windows=True)
    folder = paths["rpc_gateway"].parent
    if (folder.parts[-2:] != (TRIPLE, "release-meta")
            or any(path.parent != folder for path in paths.values())):
        raise ValueError("Expected one Windows release-meta output directory.")
    hashes = {name: producer.sha256(path) for name, path in paths.items()}
    tools.prepare(folder, hashes)
    if producer.revision() != sha:
        raise ValueError("Checkout changed during the build.")
    return {"commit": sha, "version": version, "triple": TRIPLE,
            "directory": str(folder), "observed_sha256": hashes}


def rehearse(directory, pins, scratch):
    if not scratch.is_absolute() or scratch.resolve().is_relative_to(producer.ROOT):
        raise ValueError("Choose a new absolute scratch directory outside the checkout.")
    with tools.storage.hold_private_directory(scratch, create=True, exclusive=True):
        with tools.staged(directory, pins, stage_bin=scratch / "bin"):
            probe(scratch)


def probe(scratch):
    expected = f"rpc_gateway {producer.version()} (meerkat-meta SDK stdin-RPC gateway)"
    result = subprocess.run([scratch / "bin/rpc_gateway.exe", "--version"], cwd=scratch,
                            env=producer.child_environment(os.environ, inherit_provider=False),
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                            check=True, timeout=30)
    if result.stdout.splitlines() != [expected.encode("ascii")]:
        raise ValueError("The staged rpc_gateway version differs from the selected release.")
    producer.check_browser_commands(scratch, windows=True)


TARGET = "windows-x86_64"
INSTALLER = "unpack-forge-windows.pyz"


def stage_candidate(work, bundle, built, identity, env):
    imports.stage(producer, imports.load("colony_windows_dependencies"), work, bundle, env)
    producer.stage_assets(bundle)
    imports.load("unpack-forge-windows").standalone(bundle / INSTALLER)
    # Only tools returned by this invocation of the locked build are eligible.
    # The separate 'stage' command still requires independent input pins.
    observed = built["observed_sha256"]
    with tools.staged(Path(built["directory"]), observed, stage_bin=bundle / "bin"):
        probe(bundle)
        files = producer.write_manifest(bundle, identity, {f"bin/{name}.exe" for name in source.TARGETS})
        for name in source.TARGETS:
            if files[f"bin/{name}.exe"]["sha256"] != observed[name]:
                raise ValueError("Windows executable changed before packaging.")
        archive = work / (bundle.name + ".tar.gz")
        producer.pack(bundle, archive)
    return archive, files[INSTALLER]["sha256"]


def smoke(archive, digest, installer_digest, identity, env):
    # Use the same standalone installer shipped to the user, outside the
    # source tree, and verify its bytes before running it.
    work = archive.parent
    prefix = archive.name.removesuffix(".tar.gz")
    installer = work / INSTALLER
    with tarfile.open(archive, "r:gz") as packed:
        member = packed.getmember(f"{prefix}/{INSTALLER}")
        if not member.isfile() or not 0 < member.size <= 2**20:
            raise ValueError("Invalid standalone Windows installer.")
        with packed.extractfile(member) as stream, installer.open("xb") as dest:
            dest.write(stream.read())
    if producer.sha256(installer) != installer_digest:
        raise ValueError("Windows installer differs from staged bytes.")
    base = [sys.executable, "-I", "-B", "-S"]

    def run(*args):
        return subprocess.run([*base, *args], cwd=work, env=env, stdin=subprocess.DEVNULL,
                              check=True, timeout=600, stdout=subprocess.PIPE).stdout

    destination = work / "installed"
    run(installer, archive, "--destination", destination, "--sha256", digest)
    root = destination / prefix
    launch = root / "launch.py"
    expected = f"Meerkat Connect and Forge {identity['version']} ({TARGET}, {identity['commit']})"
    if run(launch, "--version").splitlines() != [expected.encode("ascii")]:
        raise ValueError("Unpacked Windows launcher returned the wrong build.")
    run(imports.HERE / "check-windows-worker-imports.py", root)
    run(launch, "serve", "--colony", "--prepare-only", "--home", work / "state")
    print("Unpacked private Windows candidate passed launcher, worker and prepare-only checks.", flush=True)


def package(bash, sha, output):
    check_bash(bash)
    if platform.machine().upper() != "AMD64":
        raise ValueError("Build on native Windows x64.")
    if output.is_relative_to(producer.ROOT) or (output.exists() and any(output.iterdir())):
        raise ValueError("Use a new downloads directory outside the checkout.")
    if producer.revision() != sha:
        raise ValueError("Select the clean checkout's full commit.")
    env = producer.child_environment(os.environ, inherit_provider=False)
    env = {k: v for k, v in env.items() if not k.startswith(("PIP_", "PYTHON"))}
    # Git for Windows Bash is selected explicitly. Do not search for or
    # invoke a Windows .cmd shim via shell=True.
    for args in (["ci", "--silent"], ["run", "build"]):
        subprocess.run([bash, "--noprofile", "--norc", "-c", 'exec npm "$@"', "npm", *args],
                       cwd=producer.FORGE / "web", env=env, check=True)
    built = build(bash, sha)
    identity = {"schema": 1, "commit": sha, "version": built["version"], "target": TARGET}
    with tempfile.TemporaryDirectory(prefix="fw-", dir=os.environ.get("RUNNER_TEMP")) as folder:
        work = Path(folder).resolve()
        if work.is_relative_to(producer.ROOT):
            raise ValueError("Choose a temporary directory outside the checkout.")
        env.update(PIP_CONFIG_FILE=os.devnull, TEMP=str(work), TMP=str(work))
        bundle = work / f"meerkat-connect-forge-{identity['version']}-{TARGET}"
        with tools.storage.hold_private_directory(bundle, create=True, exclusive=True):
            archive, installer_digest = stage_candidate(work, bundle, built, identity, env)
        digest = producer.sha256(archive)
        smoke(archive, digest, installer_digest, identity, env)
        if producer.revision() != sha:
            raise ValueError("Checkout changed during packaging.")
        producer.finish(archive, output, identity, digest)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    commands = parser.add_subparsers(dest="action", required=True)
    for action in ("build", "package"):
        native = commands.add_parser(action, allow_abbrev=False)
        native.add_argument("--bash", type=Path, required=True)
        native.add_argument("--sha", required=True)
        if action == "package":
            native.add_argument("--output", type=Path, required=True)
    for action in ("inspect", "stage"):
        check = commands.add_parser(action, allow_abbrev=False)
        check.add_argument("directory", type=Path)
        for name in source.TARGETS:
            check.add_argument(f"--{name.replace('_', '-')}-sha256", required=True, dest=name, action="append")
        if action == "stage":
            check.add_argument("--scratch", required=True, type=Path)
    args = parser.parse_args()
    if args.action != "inspect":
        with redirect_stdout(sys.stderr):
            imports.check_host()
    if args.action == "package":
        package(args.bash, args.sha, args.output.resolve())
        return
    if args.action == "build":
        print(json.dumps(build(args.bash, args.sha), indent=2))
        return
    if any(len(vars(args)[name]) != 1 for name in source.TARGETS):
        parser.error("Supply exactly one reviewed digest per Windows tool.")
    pins = {name: vars(args)[name][0] for name in source.TARGETS}
    if args.action == "inspect":
        tools.prepare(args.directory, pins)
        print("Checked Windows tool inputs only.")
    else:
        rehearse(args.directory, pins, args.scratch)
        print("Staged Windows tools passed browser command checks.")


if __name__ == "__main__":
    main()
