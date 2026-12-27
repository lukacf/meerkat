#!/usr/bin/env bash
# Private to wasm-pack 0.13.1 in sdks/web/scripts/build-wasm.mjs. Its build mode has no
# prelinked input switch. Let Cargo answer the manifest query, then hand
# wasm-pack the checked module exactly once, where Cargo would have put it.
set -euo pipefail

if [[ $# == 5 && $1 == metadata && $2 == --format-version && $3 == 1 &&
      $4 == --manifest-path && $5 == "${WEB_RUNTIME_CRATE}/Cargo.toml" ]]; then
  export PATH="${WEB_CARGO_PATH}" CARGO="${WEB_REAL_CARGO}"
  exec "${CARGO}" "$@" --locked
fi

if [[ $# != 7 || $1 != build || $2 != --lib || $3 != --release || $4 != --target ||
      $5 != wasm32-unknown-unknown || $6 != --config || $7 != "${WEB_CARGO_CONFIG}" ||
      "$(pwd -P)" != "${WEB_RUNTIME_CRATE}" ]]; then
  echo "Unexpected Cargo invocation in the prelinked Web SDK build" >&2
  exit 1
fi

output="${CARGO_TARGET_DIR}/wasm32-unknown-unknown/release"
mkdir -p "${output}"
mv "${CARGO_TARGET_DIR}/linked.wasm" "${output}/meerkat_web_runtime.wasm"
