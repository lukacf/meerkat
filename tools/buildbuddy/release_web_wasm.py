"""Build the linked Web SDK module in a single network-disabled Linux action."""

import hashlib
import json
import os
from pathlib import Path
import resource
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib

TARGET = "wasm32-unknown-unknown"
HOST = "x86_64-unknown-linux-gnu"
JOBS = 4


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def vendor_locked_crates(archives, vendor):
    # Cargo directory sources need the lockfile's package checksum. Verify
    # each entire archive before extraction into a fresh private directory.
    for package in tomllib.loads(Path("Cargo.lock").read_text())["package"]:
        if "source" not in package:
            continue
        name = f"{package['name']}-{package['version']}"
        archive = archives / f"{name}.crate"
        digest = sha256(archive)
        if digest != package["checksum"]:
            raise ValueError(f"Cargo.lock checksum mismatch for {name}")
        with tarfile.open(archive, "r:gz") as crate:
            crate.extractall(vendor, filter="data")
        (vendor / name / ".cargo-checksum.json").write_text(
            json.dumps({"files": {}, "package": digest})
        )


def build(tmp, cargo, std_lib, node, archives, wasm, metrics):
    # rules_rust supplies the complete pinned host sysroot and rust-lld.
    # Add the matching wasm standard library without changing any input.
    rust = tmp / "rust"
    shutil.copytree(cargo.parent.parent, rust)
    (rust / "lib/rustlib" / TARGET).symlink_to(std_lib.absolute().parent)
    rustc = rust / "bin/rustc"
    version = subprocess.check_output([rustc, "--version"], text=True).strip()
    pin = tomllib.loads(Path("rust-toolchain.toml").read_text())["toolchain"]["channel"]
    if version.split()[1] != pin:
        raise ValueError(f"{version} does not match Rust pin {pin}")

    home = tmp / "cargo"
    home.mkdir()
    vendor = tmp / "vendor"
    vendor_locked_crates(archives, vendor)
    (home / "config.toml").write_text(
        'source.crates-io.replace-with = "vendored"\n'
        f'source.vendored.directory = {json.dumps(str(vendor))}\n'
    )
    # Read the exact target config used by build-wasm.mjs. No ambient
    # rustflags, feature overrides or Cargo home enter this release build.
    flags = json.loads(subprocess.check_output([
        node, "--input-type=module", "--eval",
        'import { wasmBuildEnv } from "./sdks/web/scripts/wasm-rustflags.mjs";'
        'console.log(JSON.stringify(wasmBuildEnv({}).cargoArgs));',
    ]))
    target = tmp / "target"
    env = {
        "PATH": f"{rust}/bin:{rust}/lib/rustlib/{HOST}/bin:/usr/bin:/bin",
        "HOME": str(tmp),
        "RUSTC": str(rustc),
        "CARGO_HOME": str(home),
        "CARGO_TARGET_DIR": str(target),
        "CARGO_INCREMENTAL": "0",
        "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "256",
        "CARGO_PROFILE_RELEASE_OPT_LEVEL": "s",
        "CARGO_BUILD_JOBS": str(JOBS),
        "RUSTC_WRAPPER": str(Path("scripts/release-web-sdk-rustc-wrapper").absolute()),
        "MEERKAT_WEB_WASM_HEAVY_RUSTC_LOCK": str(tmp / "catalog.lock"),
    }
    # wasm-pack 0.13.1 builds from the crate directory, with default
    # features. --frozen additionally requires a locked offline resolution.
    start = time.monotonic()
    subprocess.run(
        [rust / "bin/cargo", "build", "--lib", "--release", "--target", TARGET, *flags, "--frozen"],
        check=True,
        cwd="crates/meerkat-web-runtime",
        env=env,
    )
    elapsed = time.monotonic() - start
    # Linux propagates the largest single child's RSS through wait(2),
    # including the compiler descendants Cargo reaped. This is not the
    # aggregate working set or a measurement of a later cache hit.
    peak = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
    shutil.copyfile(target / TARGET / "release" / wasm.name, wasm)
    metrics.write_text(json.dumps({
        "peak_rss_kib": peak,
        "elapsed_seconds": round(elapsed, 3),
        "cargo_jobs": JOBS,
        "rustc": version,
        "wasm_sha256": sha256(wasm),
        "cargo_lock_sha256": sha256(Path("Cargo.lock")),
        "version": tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["package"]["version"],
    }, sort_keys=True) + "\n")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        build(Path(directory), *map(Path, sys.argv[1:]))
