#!/usr/bin/env bash
set -euo pipefail

cargo_bin="${CARGO:-}"
rustc_bin="${RUSTC:-}"

# The target carries the toolchains of both lane hosts as data; take this
# host's (the macOS path alone found a binary a Linux executor cannot run).
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64)
    host_rust_toolchain="rust_macos_aarch64__aarch64-apple-darwin__stable_tools"
    ;;
  Linux-x86_64)
    host_rust_toolchain="rust_linux_x86_64__x86_64-unknown-linux-gnu__stable_tools"
    ;;
  *)
    echo "unsupported BuildBuddy lane host: $(uname -s)-$(uname -m)" >&2
    exit 127
    ;;
esac

if [[ -z "${cargo_bin}" ]]; then
  cargo_bin="$(find "${TEST_SRCDIR:?}" -path "*${host_rust_toolchain}*/bin/cargo" \( -type f -o -type l \) | head -1)"
fi
if [[ -z "${rustc_bin}" ]]; then
  rustc_bin="$(find "${TEST_SRCDIR:?}" -path "*${host_rust_toolchain}*/bin/rustc" \( -type f -o -type l \) | head -1)"
fi
if [[ -z "${cargo_bin}" || -z "${rustc_bin}" ]]; then
  echo "rules_rust cargo/rustc runfiles were not found for ${host_rust_toolchain}" >&2
  exit 127
fi

"${cargo_bin}" --version
"${rustc_bin}" --version
python3 --version
